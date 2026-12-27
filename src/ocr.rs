//! Portable Built-In & Sidecar Tesseract OCR Engine for MicroPDF.
//!
//! Zero new Cargo dependencies, zero idle RAM, zero OS breadcrumbs:
//! - Mode 1 (**Make PDF Searchable**): Bundled portable `tesseract` produces word-level
//!   TSV boxes; MicroPDF injects an invisible (`3 Tr`) Unicode Type0/ToUnicode text
//!   layer directly onto the original PDF via `lopdf` without re-encoding images or
//!   dropping bookmarks/annotations.
//! - Mode 2 (**Extract Tables & Document**): Bundled portable `tesseract` recognizes
//!   every word box at 300 DPI and feeds MicroPDF's deterministic table & merged-header
//!   layout engine (`ocr_pages_to_export_blocks`) to export clean Markdown (`.md`),
//!   Word (`.docx`), and Excel (`.xlsx`) files in seconds.

use anyhow::{Context, Result};
use lopdf::{Dictionary, Object, Stream};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Snapshot of bundled/sideloaded Tesseract binary & `tessdata` languages discovered in `ocr/`.
#[derive(Clone, Debug, Default)]
pub struct OcrSidecarInfo {
    pub ocr_dir: PathBuf,
    pub tesseract_bin: Option<PathBuf>,
    pub tesseract_version: Option<String>,
    pub tessdata_dir: Option<PathBuf>,
    pub tesseract_langs: Vec<String>,
}

impl OcrSidecarInfo {
    pub fn tesseract_ready(&self) -> bool {
        self.tesseract_bin.is_some()
    }
}

/// A single recognized word with pixel-space bounding box from Tesseract TSV.
#[derive(Clone, Debug, PartialEq)]
pub struct OcrWord {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub conf: f32,
    pub text: String,
}

/// Per-page OCR word payload used for invisible PDF text-layer injection and structured table export.
#[derive(Clone, Debug)]
pub struct OcrPageWords {
    pub page_index: u16,
    pub page_w_pt: f32,
    pub page_h_pt: f32,
    pub img_w_px: u32,
    pub img_h_px: u32,
    pub words: Vec<OcrWord>,
}

/// Resolves the portable `ocr/` directory next to the executable (or `MICROPDF_OCR_DIR` in debug/test).
pub fn resolve_ocr_dir() -> PathBuf {
    #[cfg(any(debug_assertions, test))]
    if let Some(dir) = std::env::var_os("MICROPDF_OCR_DIR") {
        let p = PathBuf::from(dir);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            return parent.join("ocr");
        }
    }
    PathBuf::from("ocr")
}

/// Ensures `ocr/tessdata/` exists so users can drop extra `.traineddata` language packs.
pub fn ensure_ocr_dirs() -> Result<PathBuf> {
    let dir = resolve_ocr_dir();
    std::fs::create_dir_all(dir.join("tessdata"))?;
    Ok(dir)
}

fn bin_name(base: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        format!("{base}.exe")
    }
    #[cfg(not(target_os = "windows"))]
    {
        base.to_string()
    }
}

fn find_portable_or_path_binary(ocr_dir: &Path, base: &str) -> Option<PathBuf> {
    let name = bin_name(base);
    let direct = ocr_dir.join(&name);
    if direct.is_file() {
        return Some(direct);
    }
    let nested = ocr_dir.join("bin").join(&name);
    if nested.is_file() {
        return Some(nested);
    }
    // Fallback: check PATH so Linux/macOS dev machines with brew/apt installs work too.
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(&name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn configure_portable_command(cmd: &mut Command, bin: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = bin;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(lib_dir) = bin.parent().map(|p| p.join("lib")).filter(|d| d.is_dir()) {
            cmd.env("DYLD_FALLBACK_LIBRARY_PATH", lib_dir);
        }
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if let Some(lib_dir) = bin.parent().map(|p| p.join("lib")).filter(|d| d.is_dir()) {
            cmd.env("LD_LIBRARY_PATH", lib_dir);
        }
    }
}

/// Scans `ocr/` (and PATH fallback) for bundled or sideloaded Tesseract and `tessdata` languages.
pub fn discover_ocr_sidecars() -> OcrSidecarInfo {
    let ocr_dir = resolve_ocr_dir();
    let mut info = OcrSidecarInfo {
        ocr_dir: ocr_dir.clone(),
        ..Default::default()
    };

    info.tesseract_bin = find_portable_or_path_binary(&ocr_dir, "tesseract");
    let local_tessdata = ocr_dir.join("tessdata");
    if local_tessdata.is_dir() {
        info.tessdata_dir = Some(local_tessdata.clone());
        info.tesseract_langs = scan_tessdata_langs(&local_tessdata);
    }
    if let Some(ref bin) = info.tesseract_bin {
        let mut cmd = Command::new(bin);
        cmd.arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure_portable_command(&mut cmd, bin);
        if let Ok(out) = cmd.output() {
            let text = String::from_utf8_lossy(&out.stdout);
            let first = text
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            if !first.is_empty() {
                info.tesseract_version = Some(first);
            }
        }
        if info.tesseract_langs.is_empty() {
            let mut cmd = Command::new(bin);
            cmd.arg("--list-langs")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            configure_portable_command(&mut cmd, bin);
            if let Ok(out) = cmd.output() {
                let mut langs = Vec::new();
                for line in String::from_utf8_lossy(&out.stdout).lines().skip(1) {
                    let l = line.trim();
                    if !l.is_empty() && l != "osd" && !l.contains(' ') {
                        langs.push(l.to_string());
                    }
                }
                langs.sort();
                langs.dedup();
                info.tesseract_langs = langs;
            }
        }
    }

    info
}

fn scan_tessdata_langs(dir: &Path) -> Vec<String> {
    let mut langs = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return langs;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("traineddata") {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if stem != "osd" && !stem.is_empty() {
                    langs.push(stem.to_string());
                }
            }
        }
    }
    langs.sort();
    langs.dedup();
    langs
}

/// Fast sampled variance check to detect nearly blank pages before running OCR.
pub fn is_page_nearly_blank(img: &image::RgbImage) -> bool {
    let (w, h) = img.dimensions();
    if w < 8 || h < 8 {
        return true;
    }
    let step_x = (w / 64).max(1);
    let step_y = (h / 64).max(1);
    let mut dark_pixels = 0usize;
    let mut total = 0usize;
    let mut y = 0;
    while y < h {
        let mut x = 0;
        while x < w {
            let p = img.get_pixel(x, y);
            let lum = (u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000;
            if lum < 235 {
                dark_pixels += 1;
            }
            total += 1;
            x += step_x;
        }
        y += step_y;
    }
    if total == 0 {
        return true;
    }
    // Fewer than ~0.15% non-white pixels -> effectively blank page
    (dark_pixels * 1000) < (total * 2)
}

/// Parses Tesseract's `tsv` output into word-level bounding boxes.
pub fn parse_tesseract_tsv(tsv: &str) -> Vec<OcrWord> {
    let mut words = Vec::new();
    for (idx, line) in tsv.lines().enumerate() {
        if idx == 0 && line.starts_with("level\t") {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 12 {
            continue;
        }
        let Ok(level) = cols[0].trim().parse::<u8>() else {
            continue;
        };
        if level != 5 {
            continue;
        }
        let text = cols[11..].join("\t");
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(left) = cols[6].trim().parse::<i32>() else {
            continue;
        };
        let Ok(top) = cols[7].trim().parse::<i32>() else {
            continue;
        };
        let Ok(width) = cols[8].trim().parse::<i32>() else {
            continue;
        };
        let Ok(height) = cols[9].trim().parse::<i32>() else {
            continue;
        };
        let conf = cols[10].trim().parse::<f32>().unwrap_or(-1.0);
        if width <= 0 || height <= 0 || conf < 0.0 {
            continue;
        }
        words.push(OcrWord {
            left,
            top,
            width,
            height,
            conf,
            text: trimmed.to_string(),
        });
    }
    words
}

fn wait_child_with_cancel(
    mut child: Child,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<(i32, Vec<u8>, Vec<u8>)> {
    let started = Instant::now();
    // Drain stdout/stderr on helper threads so large outputs never deadlock the pipe,
    // capped at 16 MiB to avoid unbounded memory allocation.
    const MAX_CHILD_PIPE_BYTES: u64 = 16 * 1024 * 1024;
    let stdout_handle = child.stdout.take().map(|s| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = s.take(MAX_CHILD_PIPE_BYTES).read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|s| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = s.take(MAX_CHILD_PIPE_BYTES).read_to_end(&mut buf);
            buf
        })
    });

    let exit_code = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("OCR cancelled by user");
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("OCR timed out after {}s", timeout.as_secs());
        }
        match child.try_wait()? {
            Some(status) => break status.code().unwrap_or(-1),
            None => std::thread::sleep(Duration::from_millis(40)),
        }
    };

    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok((exit_code, stdout, stderr))
}

/// Runs Tesseract on a rendered PNG file and returns word-level bounding boxes.
///
/// Uses `-c tessedit_create_tsv=1 -c tessedit_create_txt=0` to a temporary `.tsv`
/// file instead of the `tsv` config file name so portable `ocr/tessdata/` folders
/// containing only `*.traineddata` (without `configs/tsv`) work reliably and UTF-8
/// output (e.g. Bangla) is never mangled by the Windows console codepage.
pub fn run_tesseract_on_png(
    tesseract_bin: &Path,
    tessdata_dir: Option<&Path>,
    png_path: &Path,
    lang: &str,
    dpi: u32,
    cancel: &AtomicBool,
) -> Result<Vec<OcrWord>> {
    let out_base = png_path.with_extension("");
    let tsv_path = png_path.with_extension("tsv");
    let _ = std::fs::remove_file(&tsv_path);

    let trimmed_lang = lang.trim();
    let safe_lang = if trimmed_lang.is_empty() {
        "eng"
    } else if !trimmed_lang.starts_with('-')
        && trimmed_lang
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'))
    {
        trimmed_lang
    } else {
        anyhow::bail!("Invalid Tesseract language code: '{trimmed_lang}'");
    };

    let mut cmd = Command::new(tesseract_bin);
    cmd.arg(png_path)
        .arg(&out_base)
        .arg("-l")
        .arg(safe_lang)
        .arg("--dpi")
        .arg(dpi.to_string());
    if let Some(td) = tessdata_dir {
        cmd.arg("--tessdata-dir").arg(td);
    }
    cmd.arg("-c")
        .arg("tessedit_create_tsv=1")
        .arg("-c")
        .arg("tessedit_create_txt=0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_portable_command(&mut cmd, tesseract_bin);

    let child = cmd.spawn().map_err(|e| {
        #[cfg(target_os = "windows")]
        if e.raw_os_error() == Some(740) {
            return anyhow::anyhow!(
                "Tesseract '{}' requires admin elevation — it looks like the UB-Mannheim installer instead of the extracted tesseract.exe binary",
                tesseract_bin.display()
            );
        }
        anyhow::anyhow!("Failed to start Tesseract '{}': {e}", tesseract_bin.display())
    })?;
    let (code, _stdout, stderr) = wait_child_with_cancel(child, cancel, Duration::from_secs(120))?;
    if code != 0 {
        let _ = std::fs::remove_file(&tsv_path);
        if code == -1073741515 {
            anyhow::bail!(
                "Tesseract is missing required .dll files (0xC0000135) — copy all .dll files next to tesseract.exe in ocr/"
            );
        }
        let err = String::from_utf8_lossy(&stderr).trim().to_string();
        anyhow::bail!("Tesseract exited with code {code}: {err}");
    }

    let tsv = std::fs::read_to_string(&tsv_path).map_err(|e| {
        let err = String::from_utf8_lossy(&stderr).trim().to_string();
        anyhow::anyhow!("Tesseract did not produce TSV output ({e}): {err}")
    })?;
    let _ = std::fs::remove_file(&tsv_path);
    Ok(parse_tesseract_tsv(&tsv))
}


/// Injects an invisible (`3 Tr`) Unicode searchable text layer onto the original PDF
/// file at `input_pdf` using `lopdf`, preserving all original images, vectors, bookmarks,
/// and annotations.
pub fn inject_ocr_text_layer(
    input_pdf: &Path,
    output_pdf: &Path,
    pages: &[OcrPageWords],
) -> Result<usize> {
    let bytes = std::fs::read(input_pdf)
        .with_context(|| format!("Failed to read '{}' for OCR text injection", input_pdf.display()))?;
    inject_ocr_text_layer_bytes(&bytes, output_pdf, pages)
}

/// Injects an invisible (`3 Tr`) Unicode searchable text layer onto a normalized PDF byte
/// buffer (e.g. produced by PDFium `doc.save_to_bytes()` so scanner-PDF quirks never cause
/// `lopdf` to drop `/XObject` image streams).
///
/// Uses a PDF Type0 (`Identity-H`) CIDFont with a `/ToUnicode` CMap so both Latin
/// and complex scripts (Bangla, Arabic, CJK) are searchable via `Ctrl+F` and copy-pasteable.
pub fn inject_ocr_text_layer_bytes(
    input_pdf_bytes: &[u8],
    output_pdf: &Path,
    pages: &[OcrPageWords],
) -> Result<usize> {
    let mut doc = lopdf::Document::load_mem(input_pdf_bytes)
        .context("Failed to load normalized PDF bytes for OCR text injection")?;
    let page_map = doc.get_pages(); // 1-based page_num -> ObjectId

    // Collect all unique UTF-16 code units used across all OCR words so we can build
    // a compact, 100% spec-compliant `/ToUnicode` CMap.
    let mut unique_u16: BTreeMap<u16, ()> = BTreeMap::new();
    for p in pages {
        for w in &p.words {
            for unit in w.text.encode_utf16() {
                unique_u16.insert(unit, ());
            }
            unique_u16.insert(0x0020, ());
        }
    }
    if unique_u16.is_empty() {
        save_lopdf_atomic(&mut doc, output_pdf)?;
        return Ok(0);
    }

    let to_unicode_bytes = build_identity_tounicode_cmap(&unique_u16);
    let to_unicode_id = doc.add_object(Stream::new(Dictionary::new(), to_unicode_bytes));

    let mut font_desc = Dictionary::new();
    font_desc.set("Type", Object::Name(b"FontDescriptor".to_vec()));
    font_desc.set("FontName", Object::Name(b"MicroPDF-OCR-Invisible".to_vec()));
    font_desc.set("Flags", Object::Integer(4));
    font_desc.set(
        "FontBBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(-200),
            Object::Integer(1000),
            Object::Integer(900),
        ]),
    );
    font_desc.set("ItalicAngle", Object::Integer(0));
    font_desc.set("Ascent", Object::Integer(800));
    font_desc.set("Descent", Object::Integer(-200));
    font_desc.set("CapHeight", Object::Integer(700));
    font_desc.set("StemV", Object::Integer(80));
    let font_desc_id = doc.add_object(Object::Dictionary(font_desc));

    let mut cid_sys_info = Dictionary::new();
    cid_sys_info.set("Registry", Object::string_literal("Adobe"));
    cid_sys_info.set("Ordering", Object::string_literal("Identity"));
    cid_sys_info.set("Supplement", Object::Integer(0));

    let mut cid_font = Dictionary::new();
    cid_font.set("Type", Object::Name(b"Font".to_vec()));
    cid_font.set("Subtype", Object::Name(b"CIDFontType2".to_vec()));
    cid_font.set("BaseFont", Object::Name(b"MicroPDF-OCR-Invisible".to_vec()));
    cid_font.set("CIDSystemInfo", Object::Dictionary(cid_sys_info));
    cid_font.set("FontDescriptor", Object::Reference(font_desc_id));
    cid_font.set("DW", Object::Integer(500));
    // Keep space CID (0x0020) narrow so intra-cell spaces never bloat word boxes
    // into adjacent borderless table columns.
    cid_font.set(
        "W",
        Object::Array(vec![
            Object::Integer(32),
            Object::Array(vec![Object::Integer(100)]),
        ]),
    );
    let cid_font_id = doc.add_object(Object::Dictionary(cid_font));

    let mut type0_font = Dictionary::new();
    type0_font.set("Type", Object::Name(b"Font".to_vec()));
    type0_font.set("Subtype", Object::Name(b"Type0".to_vec()));
    type0_font.set("BaseFont", Object::Name(b"MicroPDF-OCR-Invisible".to_vec()));
    type0_font.set("Encoding", Object::Name(b"Identity-H".to_vec()));
    type0_font.set(
        "DescendantFonts",
        Object::Array(vec![Object::Reference(cid_font_id)]),
    );
    type0_font.set("ToUnicode", Object::Reference(to_unicode_id));
    let ocr_font_id = doc.add_object(Object::Dictionary(type0_font));

    let mut injected_words = 0usize;
    for page_data in pages {
        if page_data.words.is_empty() || page_data.img_w_px == 0 || page_data.img_h_px == 0 {
            continue;
        }
        let page_num_1based = u32::from(page_data.page_index) + 1;
        let Some(&page_id) = page_map.get(&page_num_1based) else {
            continue;
        };

        // Ensure `/Resources -> /Font -> /F_MOCR` points to our invisible Type0 font.
        attach_font_to_page(&mut doc, page_id, b"F_MOCR", ocr_font_id)?;

        // Build invisible text content stream (`3 Tr`).
        let sx = page_data.page_w_pt / (page_data.img_w_px as f32);
        let sy = page_data.page_h_pt / (page_data.img_h_px as f32);
        let mut ops = String::with_capacity(page_data.words.len() * 64 + 32);
        ops.push_str("q\nBT\n3 Tr\n");

        for (idx, w) in page_data.words.iter().enumerate() {
            let units: Vec<u16> = w.text.encode_utf16().collect();
            if units.is_empty() {
                continue;
            }
            let x_pt = (w.left as f32 * sx).clamp(0.0, page_data.page_w_pt);
            let h_pt = (w.height as f32 * sy).clamp(4.0, 200.0);
            let w_pt = (w.width as f32 * sx).max(2.0);
            let y_pt = (page_data.page_h_pt - ((w.top + w.height) as f32 * sy))
                .clamp(0.0, page_data.page_h_pt);

            // Each CID has default width 500/1000 = 0.5 * font_size.
            // Scale Tz so the invisible selection box matches the scanned word width.
            let unscaled_w = (units.len() as f32) * 0.5 * h_pt;
            let tz = if unscaled_w > 0.1 {
                (w_pt / unscaled_w * 100.0).clamp(15.0, 800.0)
            } else {
                100.0
            };

            // Only emit a trailing space when the next word sits closely on the same
            // baseline (same sentence/table cell). Omitting it across wide column gaps
            // preserves exact cell right-edges for borderless table column detection.
            let needs_trailing_space = page_data.words.get(idx + 1).is_some_and(|next| {
                let cur_mid_y = (w.top as f32 + w.height as f32 * 0.5) * sy;
                let nxt_mid_y = (next.top as f32 + next.height as f32 * 0.5) * sy;
                let same_line = (cur_mid_y - nxt_mid_y).abs() <= h_pt * 0.65;
                let gap_pt = (next.left as f32 * sx) - (x_pt + w_pt);
                same_line && gap_pt >= -h_pt * 0.3 && gap_pt < (h_pt * 1.15).max(8.0)
            });

            let mut hex = String::with_capacity((units.len() + usize::from(needs_trailing_space)) * 4);
            for u in &units {
                use std::fmt::Write as _;
                let _ = write!(&mut hex, "{u:04X}");
            }
            if needs_trailing_space {
                hex.push_str("0020");
            }

            use std::fmt::Write as _;
            let _ = writeln!(
                &mut ops,
                "/F_MOCR {h_pt:.2} Tf {tz:.1} Tz 1 0 0 1 {x_pt:.2} {y_pt:.2} Tm <{hex}> Tj"
            );
            injected_words += 1;
        }
        ops.push_str("ET\nQ\n");

        let stream_id = doc.add_object(Stream::new(Dictionary::new(), ops.into_bytes()));
        append_content_stream_to_page(&mut doc, page_id, stream_id)?;
    }

    save_lopdf_atomic(&mut doc, output_pdf)?;
    Ok(injected_words)
}

fn save_lopdf_atomic(doc: &mut lopdf::Document, output_pdf: &Path) -> Result<()> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes)
        .with_context(|| format!("Failed to serialize searchable PDF '{}'", output_pdf.display()))?;
    crate::engine::PdfEngine::write_atomic(output_pdf, &bytes)
        .with_context(|| format!("Failed to save searchable PDF '{}'", output_pdf.display()))?;
    Ok(())
}

fn build_identity_tounicode_cmap(units: &BTreeMap<u16, ()>) -> Vec<u8> {
    let mut s = String::from(
        "/CIDInit /ProcSet findresource begin\n\
         12 dict begin\n\
         begincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n\
         /CMapType 2 def\n\
         1 begincodespacerange\n\
         <0000> <FFFF>\n\
         endcodespacerange\n",
    );
    let keys: Vec<u16> = units.keys().copied().collect();
    for chunk in keys.chunks(100) {
        use std::fmt::Write as _;
        let _ = writeln!(&mut s, "{} beginbfchar", chunk.len());
        for &u in chunk {
            let _ = writeln!(&mut s, "<{u:04X}> <{u:04X}>");
        }
        s.push_str("endbfchar\n");
    }
    s.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    s.into_bytes()
}

/// Walks the `/Parent` chain of `page_id` to find any inherited `/Resources` dictionary
/// (resolving indirect references) so adding an OCR font never shadows parent XObject images.
fn find_inherited_resources_dict(
    doc: &lopdf::Document,
    page_id: lopdf::ObjectId,
) -> Option<Dictionary> {
    let mut cur_id = page_id;
    for _ in 0..32 {
        let parent_id = doc
            .get_object(cur_id)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .and_then(|d| d.get(b"Parent").ok())
            .and_then(|o| o.as_reference().ok())?;
        if let Ok(p_dict) = doc.get_object(parent_id).and_then(|o| o.as_dict()) {
            if let Ok(res_obj) = p_dict.get(b"Resources") {
                if let Ok(r_ref) = res_obj.as_reference() {
                    if let Ok(d) = doc.get_object(r_ref).and_then(|o| o.as_dict()) {
                        return Some(d.clone());
                    }
                } else if let Ok(d) = res_obj.as_dict() {
                    return Some(d.clone());
                }
            }
        }
        cur_id = parent_id;
    }
    None
}

fn attach_font_to_page(
    doc: &mut lopdf::Document,
    page_id: lopdf::ObjectId,
    font_name: &[u8],
    font_id: lopdf::ObjectId,
) -> Result<()> {
    // Resolve or create `/Resources` dictionary on the page (handling indirect references safely).
    let res_ref = doc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"Resources").ok())
        .and_then(|o| o.as_reference().ok());

    if let Some(res_id) = res_ref {
        let font_ref = doc
            .get_object(res_id)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .and_then(|d| d.get(b"Font").ok())
            .and_then(|o| o.as_reference().ok());
        if let Some(f_id) = font_ref {
            if let Ok(Object::Dictionary(f_dict)) = doc.get_object_mut(f_id) {
                f_dict.set(font_name.to_vec(), Object::Reference(font_id));
                return Ok(());
            }
        }
        if let Ok(Object::Dictionary(res_dict)) = doc.get_object_mut(res_id) {
            if let Ok(Object::Dictionary(f_dict)) = res_dict.get_mut(b"Font") {
                f_dict.set(font_name.to_vec(), Object::Reference(font_id));
            } else {
                let mut f_dict = Dictionary::new();
                f_dict.set(font_name.to_vec(), Object::Reference(font_id));
                res_dict.set("Font", Object::Dictionary(f_dict));
            }
            return Ok(());
        }
    }

    // Inline `/Resources` dictionary on the page object.
    let font_ref = doc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"Resources").ok())
        .and_then(|o| o.as_dict().ok())
        .and_then(|r| r.get(b"Font").ok())
        .and_then(|o| o.as_reference().ok());
    if let Some(f_id) = font_ref {
        if let Ok(Object::Dictionary(f_dict)) = doc.get_object_mut(f_id) {
            f_dict.set(font_name.to_vec(), Object::Reference(font_id));
            return Ok(());
        }
    }

    // If the page has no direct `/Resources`, clone any inherited `/Resources` from `/Parent`
    // before adding the OCR font so shared XObject images / fonts are never shadowed.
    let has_direct_res = doc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .is_some_and(|d| d.has(b"Resources"));
    let inherited_res = if !has_direct_res {
        find_inherited_resources_dict(doc, page_id)
    } else {
        None
    };

    if let Some(mut res_dict) = inherited_res {
        let inh_font_ref = res_dict.get(b"Font").ok().and_then(|o| o.as_reference().ok());
        if let Some(f_id) = inh_font_ref {
            let mut cloned_fonts = doc
                .get_object(f_id)
                .ok()
                .and_then(|o| o.as_dict().ok())
                .cloned()
                .unwrap_or_default();
            cloned_fonts.set(font_name.to_vec(), Object::Reference(font_id));
            res_dict.set("Font", Object::Dictionary(cloned_fonts));
        } else if let Ok(Object::Dictionary(f_dict)) = res_dict.get_mut(b"Font") {
            f_dict.set(font_name.to_vec(), Object::Reference(font_id));
        } else {
            let mut f_dict = Dictionary::new();
            f_dict.set(font_name.to_vec(), Object::Reference(font_id));
            res_dict.set("Font", Object::Dictionary(f_dict));
        }
        if let Ok(Object::Dictionary(page_dict)) = doc.get_object_mut(page_id) {
            page_dict.set("Resources", Object::Dictionary(res_dict));
        }
        return Ok(());
    }

    if let Ok(Object::Dictionary(page_dict)) = doc.get_object_mut(page_id) {
        if let Ok(Object::Dictionary(res_dict)) = page_dict.get_mut(b"Resources") {
            if let Ok(Object::Dictionary(f_dict)) = res_dict.get_mut(b"Font") {
                f_dict.set(font_name.to_vec(), Object::Reference(font_id));
            } else {
                let mut f_dict = Dictionary::new();
                f_dict.set(font_name.to_vec(), Object::Reference(font_id));
                res_dict.set("Font", Object::Dictionary(f_dict));
            }
        } else {
            let mut f_dict = Dictionary::new();
            f_dict.set(font_name.to_vec(), Object::Reference(font_id));
            let mut res_dict = Dictionary::new();
            res_dict.set("Font", Object::Dictionary(f_dict));
            page_dict.set("Resources", Object::Dictionary(res_dict));
        }
    }
    Ok(())
}

fn append_content_stream_to_page(
    doc: &mut lopdf::Document,
    page_id: lopdf::ObjectId,
    stream_id: lopdf::ObjectId,
) -> Result<()> {
    let existing = doc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"Contents").ok())
        .cloned();

    // Flatten indirect `/Contents` arrays (e.g. `8 0 obj [14 0 R]`) because PDF
    // forbids nested arrays inside `/Contents`.
    let new_contents = match existing {
        Some(Object::Array(mut arr)) => {
            arr.push(Object::Reference(stream_id));
            Object::Array(arr)
        }
        Some(Object::Reference(existing_ref)) => {
            if let Ok(Object::Array(mut inner_arr)) = doc.get_object(existing_ref).cloned() {
                inner_arr.push(Object::Reference(stream_id));
                Object::Array(inner_arr)
            } else {
                Object::Array(vec![
                    Object::Reference(existing_ref),
                    Object::Reference(stream_id),
                ])
            }
        }
        _ => Object::Reference(stream_id),
    };

    if let Ok(Object::Dictionary(page_dict)) = doc.get_object_mut(page_id) {
        page_dict.set("Contents", new_contents);
    }
    Ok(())
}

/// Helper to create a private temporary directory for rendered OCR page PNGs.
pub fn make_ocr_temp_dir() -> Result<PathBuf> {
    let mut rand_bytes = [0u8; 8];
    crate::config_crypto::fill_os_random(&mut rand_bytes)
        .context("Failed to obtain OS random bytes for OCR temp directory")?;
    let rand_hex: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!(
        "micropdf_ocr_{}_{}",
        std::process::id(),
        rand_hex
    ));
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir(&dir)?;
    }
    Ok(dir)
}

/// Opens an existing local directory in the OS file manager (Windows Explorer / Finder / xdg-open).
pub fn open_local_folder(dir: &Path) -> Result<()> {
    if !dir.is_dir() {
        anyhow::bail!("Directory does not exist: '{}'", dir.display());
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer").arg(dir).spawn()?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg("--").arg(dir).spawn()?;
        return Ok(());
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(dir).spawn()?;
        Ok(())
    }
}

/// Shared cancellation token alias for convenience.
pub type OcrCancelFlag = Arc<AtomicBool>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_tesseract_tsv_extracts_words_and_unicode() {
        let sample = concat!(
            "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n",
            "1\t1\t0\t0\t0\t0\t0\t0\t1000\t1400\t-1\t\n",
            "5\t1\t1\t1\t1\t1\t120\t200\t85\t24\t96.5\tHello\n",
            "5\t1\t1\t1\t1\t2\t215\t200\t110\t26\t92.0\tবাংলা\n",
            "5\t1\t1\t1\t1\t3\t330\t200\t0\t20\t80.0\tZeroWidth\n",
            "5\t1\t1\t1\t1\t4\t340\t200\t40\t20\t-1\tLowConf\n",
        );
        let words = parse_tesseract_tsv(sample);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].text, "Hello");
        assert_eq!(words[0].left, 120);
        assert_eq!(words[1].text, "বাংলা");
        assert_eq!(words[1].width, 110);
    }

    #[test]
    fn test_scan_tessdata_langs_filters_osd_and_sorts() {
        let tmp = make_ocr_temp_dir().unwrap();
        std::fs::write(tmp.join("ben.traineddata"), b"stub").unwrap();
        std::fs::write(tmp.join("eng.traineddata"), b"stub").unwrap();
        std::fs::write(tmp.join("osd.traineddata"), b"stub").unwrap();
        std::fs::write(tmp.join("notes.txt"), b"ignore").unwrap();

        let langs = scan_tessdata_langs(&tmp);
        assert_eq!(langs, vec!["ben".to_string(), "eng".to_string()]);
        let _ = std::fs::remove_dir_all(&tmp);
    }


    #[test]
    fn test_is_page_nearly_blank() {
        let blank = image::RgbImage::from_pixel(200, 200, image::Rgb([255, 255, 255]));
        assert!(is_page_nearly_blank(&blank));

        let mut with_text = blank.clone();
        for y in 40..60 {
            for x in 20..180 {
                with_text.put_pixel(x, y, image::Rgb([20, 20, 20]));
            }
        }
        assert!(!is_page_nearly_blank(&with_text));
    }

    #[test]
    fn test_inject_ocr_text_layer_preserves_pdf_and_adds_tounicode() {
        // Create a tiny valid 1-page PDF in memory via lopdf
        let tmp = make_ocr_temp_dir().unwrap();
        let in_pdf = tmp.join("in.pdf");
        let out_pdf = tmp.join("out.pdf");

        let mut doc = lopdf::Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let mut page_dict = Dictionary::new();
        page_dict.set("Type", Object::Name(b"Page".to_vec()));
        page_dict.set("Parent", Object::Reference(pages_id));
        page_dict.set(
            "MediaBox",
            Object::Array(vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Integer(612),
                Object::Integer(792),
            ]),
        );
        let page_id = doc.add_object(Object::Dictionary(page_dict));

        let mut pages_dict = Dictionary::new();
        pages_dict.set("Type", Object::Name(b"Pages".to_vec()));
        pages_dict.set("Kids", Object::Array(vec![Object::Reference(page_id)]));
        pages_dict.set("Count", Object::Integer(1));
        doc.objects.insert(pages_id, Object::Dictionary(pages_dict));

        let mut catalog_dict = Dictionary::new();
        catalog_dict.set("Type", Object::Name(b"Catalog".to_vec()));
        catalog_dict.set("Pages", Object::Reference(pages_id));
        let catalog_id = doc.add_object(Object::Dictionary(catalog_dict));
        doc.trailer.set("Root", catalog_id);
        doc.save(&in_pdf).unwrap();

        let words = vec![OcrPageWords {
            page_index: 0,
            page_w_pt: 612.0,
            page_h_pt: 792.0,
            img_w_px: 2550,
            img_h_px: 3300,
            words: vec![
                OcrWord {
                    left: 100,
                    top: 150,
                    width: 240,
                    height: 48,
                    conf: 95.0,
                    text: "MicroPDF".to_string(),
                },
                OcrWord {
                    left: 360,
                    top: 150,
                    width: 220,
                    height: 48,
                    conf: 91.0,
                    text: "বাংলা".to_string(),
                },
            ],
        }];

        let count = inject_ocr_text_layer(&in_pdf, &out_pdf, &words).unwrap();
        assert_eq!(count, 2);

        let reloaded = lopdf::Document::load(&out_pdf).unwrap();
        assert_eq!(reloaded.get_pages().len(), 1);
        let raw_bytes = std::fs::read(&out_pdf).unwrap();
        let raw_str = String::from_utf8_lossy(&raw_bytes);
        assert!(raw_str.contains("MicroPDF-OCR-Invisible"));
        assert!(raw_str.contains("Identity-H"));
        assert!(raw_str.contains("3 Tr"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_inject_flattens_indirect_contents_array_and_preserves_xobject() {
        let tmp = make_ocr_temp_dir().unwrap();
        let out_pdf = tmp.join("out_flat.pdf");

        let mut doc = lopdf::Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let orig_stream_id = doc.add_object(Stream::new(Dictionary::new(), b"q 600 0 0 800 0 0 cm /ori1 Do Q\n".to_vec()));
        let indirect_contents_arr_id = doc.add_object(Object::Array(vec![Object::Reference(orig_stream_id)]));
        let xobj_id = doc.add_object(Stream::new(Dictionary::new(), vec![0xFF, 0xD8, 0xFF, 0xD9]));

        let mut xobj_dict = Dictionary::new();
        xobj_dict.set("ori1", Object::Reference(xobj_id));
        let mut res_dict = Dictionary::new();
        res_dict.set("XObject", Object::Dictionary(xobj_dict));

        let mut page_dict = Dictionary::new();
        page_dict.set("Type", Object::Name(b"Page".to_vec()));
        page_dict.set("Parent", Object::Reference(pages_id));
        page_dict.set("Contents", Object::Reference(indirect_contents_arr_id));
        page_dict.set("Resources", Object::Dictionary(res_dict));
        page_dict.set(
            "MediaBox",
            Object::Array(vec![0.into(), 0.into(), 600.into(), 800.into()]),
        );
        let page_id = doc.add_object(Object::Dictionary(page_dict));

        let mut pages_dict = Dictionary::new();
        pages_dict.set("Type", Object::Name(b"Pages".to_vec()));
        pages_dict.set("Kids", Object::Array(vec![Object::Reference(page_id)]));
        pages_dict.set("Count", Object::Integer(1));
        doc.objects.insert(pages_id, Object::Dictionary(pages_dict));

        let mut catalog_dict = Dictionary::new();
        catalog_dict.set("Type", Object::Name(b"Catalog".to_vec()));
        catalog_dict.set("Pages", Object::Reference(pages_id));
        let catalog_id = doc.add_object(Object::Dictionary(catalog_dict));
        doc.trailer.set("Root", catalog_id);

        let mut in_bytes = Vec::new();
        doc.save_to(&mut in_bytes).unwrap();

        let words = vec![OcrPageWords {
            page_index: 0,
            page_w_pt: 600.0,
            page_h_pt: 800.0,
            img_w_px: 1200,
            img_h_px: 1600,
            words: vec![OcrWord {
                left: 50,
                top: 50,
                width: 100,
                height: 30,
                conf: 95.0,
                text: "Bank".to_string(),
            }],
        }];

        let count = inject_ocr_text_layer_bytes(&in_bytes, &out_pdf, &words).unwrap();
        assert_eq!(count, 1);

        let reloaded = lopdf::Document::load(&out_pdf).unwrap();
        let reloaded_page_id = *reloaded.get_pages().get(&1).unwrap();
        let reloaded_page = reloaded.get_object(reloaded_page_id).unwrap().as_dict().unwrap();
        let contents = reloaded_page.get(b"Contents").unwrap().as_array().unwrap();
        // First item must be the original content stream directly, NOT the indirect array object.
        assert_eq!(contents.len(), 2);
        assert_eq!(contents[0].as_reference().unwrap(), orig_stream_id);
        assert!(reloaded.get_object(xobj_id).is_ok());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_inject_ocr_omits_trailing_space_across_column_gaps() {
        let tmp = make_ocr_temp_dir().unwrap();
        let out_pdf = tmp.join("out_cols.pdf");

        let mut doc = lopdf::Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let mut page_dict = Dictionary::new();
        page_dict.set("Type", Object::Name(b"Page".to_vec()));
        page_dict.set("Parent", Object::Reference(pages_id));
        page_dict.set(
            "MediaBox",
            Object::Array(vec![0.into(), 0.into(), 600.into(), 800.into()]),
        );
        let page_id = doc.add_object(Object::Dictionary(page_dict));

        let mut pages_dict = Dictionary::new();
        pages_dict.set("Type", Object::Name(b"Pages".to_vec()));
        pages_dict.set("Kids", Object::Array(vec![Object::Reference(page_id)]));
        pages_dict.set("Count", Object::Integer(1));
        doc.objects.insert(pages_id, Object::Dictionary(pages_dict));

        let mut catalog_dict = Dictionary::new();
        catalog_dict.set("Type", Object::Name(b"Catalog".to_vec()));
        catalog_dict.set("Pages", Object::Reference(pages_id));
        let catalog_id = doc.add_object(Object::Dictionary(catalog_dict));
        doc.trailer.set("Root", catalog_id);

        let mut in_bytes = Vec::new();
        doc.save_to(&mut in_bytes).unwrap();

        // Scale 1:1 (600px -> 600pt): "Average" (130..162) + "Balance" (165..197) are
        // 3pt apart (same cell), while "Interest" starts at x=250 (53pt column gap).
        let words = vec![OcrPageWords {
            page_index: 0,
            page_w_pt: 600.0,
            page_h_pt: 800.0,
            img_w_px: 600,
            img_h_px: 800,
            words: vec![
                OcrWord { left: 130, top: 100, width: 32, height: 8, conf: 95.0, text: "Average".into() },
                OcrWord { left: 165, top: 100, width: 32, height: 8, conf: 95.0, text: "Balance".into() },
                OcrWord { left: 250, top: 100, width: 32, height: 8, conf: 95.0, text: "Interest".into() },
            ],
        }];

        let count = inject_ocr_text_layer_bytes(&in_bytes, &out_pdf, &words).unwrap();
        assert_eq!(count, 3);

        let reloaded = lopdf::Document::load(&out_pdf).unwrap();
        let pid = *reloaded.get_pages().get(&1).unwrap();
        let content_bytes = reloaded.get_page_content(pid);
        let content_str = String::from_utf8_lossy(&content_bytes);
        // "Average" (followed 3pt later by "Balance") gets trailing space 0020.
        assert!(content_str.contains("<00410076006500720061006700650020> Tj"));
        // "Balance" (followed 53pt later by "Interest" across a column gap) has NO trailing 0020.
        assert!(content_str.contains("<00420061006C0061006E00630065> Tj"));
        assert!(!content_str.contains("<00420061006C0061006E006300650020> Tj"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_ocr_preserves_inherited_parent_resources() {
        let tmp = std::env::temp_dir().join(format!("micropdf_ocr_inh_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let out_pdf = tmp.join("searchable_inherited.pdf");

        let mut doc = lopdf::Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let xobj_id = doc.add_object(lopdf::Object::Stream(lopdf::Stream::new(
            lopdf::Dictionary::new(),
            vec![0u8; 4],
        )));
        let mut xobj_dict = lopdf::Dictionary::new();
        xobj_dict.set("Im0", lopdf::Object::Reference(xobj_id));
        let mut parent_res = lopdf::Dictionary::new();
        parent_res.set("XObject", lopdf::Object::Dictionary(xobj_dict));

        // Page intentionally omits /Resources so it inherits /XObject /Im0 from /Parent
        let content_id = doc.add_object(lopdf::Object::Stream(lopdf::Stream::new(
            lopdf::Dictionary::new(),
            b"q 600 0 0 800 0 0 cm /Im0 Do Q\n".to_vec(),
        )));
        let mut pdict = lopdf::Dictionary::new();
        pdict.set("Type", lopdf::Object::Name(b"Page".to_vec()));
        pdict.set("Parent", lopdf::Object::Reference(pages_id));
        pdict.set(
            "MediaBox",
            lopdf::Object::Array(vec![0.into(), 0.into(), 600.into(), 800.into()]),
        );
        pdict.set("Contents", lopdf::Object::Reference(content_id));
        let page_id = doc.add_object(lopdf::Object::Dictionary(pdict));

        let mut pages_dict = lopdf::Dictionary::new();
        pages_dict.set("Type", lopdf::Object::Name(b"Pages".to_vec()));
        pages_dict.set("Kids", lopdf::Object::Array(vec![page_id.into()]));
        pages_dict.set("Count", lopdf::Object::Integer(1));
        pages_dict.set("Resources", lopdf::Object::Dictionary(parent_res));
        doc.objects.insert(pages_id, lopdf::Object::Dictionary(pages_dict));

        let mut cat = lopdf::Dictionary::new();
        cat.set("Type", lopdf::Object::Name(b"Catalog".to_vec()));
        cat.set("Pages", lopdf::Object::Reference(pages_id));
        let cat_id = doc.add_object(lopdf::Object::Dictionary(cat));
        doc.trailer.set("Root", lopdf::Object::Reference(cat_id));

        let mut in_bytes = Vec::new();
        doc.save_to(&mut in_bytes).unwrap();

        let words = vec![OcrPageWords {
            page_index: 0,
            page_w_pt: 600.0,
            page_h_pt: 800.0,
            img_w_px: 600,
            img_h_px: 800,
            words: vec![OcrWord {
                left: 50,
                top: 50,
                width: 60,
                height: 12,
                conf: 96.0,
                text: "ScanText".into(),
            }],
        }];
        let count = inject_ocr_text_layer_bytes(&in_bytes, &out_pdf, &words).unwrap();
        assert_eq!(count, 1);

        let reloaded = lopdf::Document::load(&out_pdf).unwrap();
        let pid = *reloaded.get_pages().get(&1).unwrap();
        let pdict = reloaded.get_object(pid).unwrap().as_dict().unwrap();
        let res = pdict.get(b"Resources").unwrap().as_dict().unwrap();
        let xobjs = res.get(b"XObject").unwrap().as_dict().unwrap();
        assert!(
            xobjs.has(b"Im0"),
            "inherited /XObject /Im0 must be preserved after OCR font injection"
        );
        let fonts = res.get(b"Font").unwrap().as_dict().unwrap();
        assert!(fonts.has(b"F_MOCR"), "OCR font /F_MOCR must be attached");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
