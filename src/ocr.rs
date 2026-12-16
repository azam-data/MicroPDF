//! Portable Sidecar OCR Engine for MicroPDF.
//!
//! Zero new Cargo dependencies, zero idle RAM, zero OS breadcrumbs:
//! - Mode 1 (**Make PDF Searchable**): Sideloaded `tesseract` produces word-level
//!   TSV boxes; MicroPDF injects an invisible (`3 Tr`) Unicode Type0/ToUnicode text
//!   layer directly onto the original PDF via `lopdf` without re-encoding images or
//!   dropping bookmarks/annotations.
//! - Mode 2 (**Extract Markdown / Tables**): Sideloaded `llama.cpp`
//!   (`llama-mtmd-cli` or `llama-server`) runs compact vision-language models such
//!   as IBM `Granite-Docling-258M` (GGUF + `mmproj`) and converts DocTags / OTSL
//!   tables into clean GitHub-Flavored Markdown.

use anyhow::{Context, Result};
use lopdf::{Dictionary, Object, Stream};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Discovered GGUF vision-language model + multimodal projector pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OcrVlmModel {
    pub display_name: String,
    pub model_path: PathBuf,
    pub mmproj_path: PathBuf,
    pub size_mb: u64,
}

/// Snapshot of sideloaded OCR binaries & models discovered in `ocr/`.
#[derive(Clone, Debug, Default)]
pub struct OcrSidecarInfo {
    pub ocr_dir: PathBuf,
    pub tesseract_bin: Option<PathBuf>,
    pub tesseract_version: Option<String>,
    pub tessdata_dir: Option<PathBuf>,
    pub tesseract_langs: Vec<String>,
    pub llama_mtmd_bin: Option<PathBuf>,
    pub llama_server_bin: Option<PathBuf>,
    pub vlm_models: Vec<OcrVlmModel>,
}

impl OcrSidecarInfo {
    pub fn tesseract_ready(&self) -> bool {
        self.tesseract_bin.is_some()
    }

    pub fn vlm_ready(&self) -> bool {
        (self.llama_mtmd_bin.is_some() || self.llama_server_bin.is_some())
            && !self.vlm_models.is_empty()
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

/// Per-page OCR word payload used to inject an invisible PDF text layer.
#[derive(Clone, Debug)]
pub struct OcrPageWords {
    pub page_index: u16,
    pub page_w_pt: f32,
    pub page_h_pt: f32,
    pub img_w_px: u32,
    pub img_h_px: u32,
    pub words: Vec<OcrWord>,
}

/// Resolves the portable `ocr/` directory next to the executable (or `MICROPDF_OCR_DIR`).
pub fn resolve_ocr_dir() -> PathBuf {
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

/// Ensures `ocr/`, `ocr/tessdata/`, and `ocr/models/` exist for user sideloading.
pub fn ensure_ocr_dirs() -> Result<PathBuf> {
    let dir = resolve_ocr_dir();
    std::fs::create_dir_all(dir.join("tessdata"))?;
    std::fs::create_dir_all(dir.join("models"))?;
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
    // Fallback: check PATH so Linux/macOS users with brew/apt installs work too.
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

fn configure_hidden_command(cmd: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cmd;
    }
}

/// Scans `ocr/` (and PATH fallback) for Tesseract, tessdata languages, and llama.cpp GGUF models.
pub fn discover_ocr_sidecars() -> OcrSidecarInfo {
    let ocr_dir = resolve_ocr_dir();
    let mut info = OcrSidecarInfo {
        ocr_dir: ocr_dir.clone(),
        ..Default::default()
    };

    // 1. Tesseract + tessdata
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
        configure_hidden_command(&mut cmd);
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
            configure_hidden_command(&mut cmd);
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

    // 2. llama.cpp multimodal binaries + GGUF models
    info.llama_mtmd_bin = find_portable_or_path_binary(&ocr_dir, "llama-mtmd-cli");
    info.llama_server_bin = find_portable_or_path_binary(&ocr_dir, "llama-server");

    let models_dir = ocr_dir.join("models");
    if models_dir.is_dir() {
        info.vlm_models = discover_vlm_models(&models_dir);
    }
    if info.vlm_models.is_empty() && ocr_dir.is_dir() {
        info.vlm_models = discover_vlm_models(&ocr_dir);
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

/// Discovers GGUF model + `mmproj` projector pairs inside `dir`.
pub fn discover_vlm_models(dir: &Path) -> Vec<OcrVlmModel> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut models = Vec::new();
    let mut mmprojs = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext_ok = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("gguf"));
        if !ext_ok {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.contains("mmproj") {
            mmprojs.push(path);
        } else {
            models.push(path);
        }
    }
    models.sort();
    mmprojs.sort();

    let mut paired = Vec::new();
    for m in models {
        let m_stem = m
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("model")
            .to_string();
        let m_lower = m_stem.to_ascii_lowercase();
        let matched_proj = mmprojs
            .iter()
            .max_by_key(|p| {
                let p_lower = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                // Score shared tokens between model filename and mmproj filename
                let tokens: Vec<&str> = m_lower
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .filter(|t| t.len() >= 3)
                    .collect();
                tokens.iter().filter(|t| p_lower.contains(**t)).count()
            })
            .cloned();

        if let Some(mmproj_path) = matched_proj {
            let m_bytes = std::fs::metadata(&m).map(|md| md.len()).unwrap_or(0);
            let p_bytes = std::fs::metadata(&mmproj_path).map(|md| md.len()).unwrap_or(0);
            let size_mb = (m_bytes + p_bytes) / (1024 * 1024);
            paired.push(OcrVlmModel {
                display_name: m_stem,
                model_path: m,
                mmproj_path,
                size_mb,
            });
        }
    }
    paired
}

/// Fast sampled variance check to detect nearly blank pages (prevents VLM hallucinations).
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
    // Drain stdout/stderr on helper threads so large outputs never deadlock the pipe.
    let stdout_handle = child.stdout.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = s.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = s.read_to_end(&mut buf);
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

    let mut cmd = Command::new(tesseract_bin);
    cmd.arg(png_path)
        .arg(&out_base)
        .arg("-l")
        .arg(if lang.trim().is_empty() { "eng" } else { lang.trim() })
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
    configure_hidden_command(&mut cmd);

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

/// Official IBM `granite-docling-258M` Jinja chat template.
///
/// Several popular GGUF conversions (such as `infil00p/granite-docling-258M-GGUF`) omit
/// `tokenizer.chat_template` from GGUF metadata, causing `llama.cpp` to fall back to
/// ChatML (`<|im_start|>...<|im_end|>`) and output degenerate control-token loops.
/// Passing this template explicitly with `--jinja --chat-template` fixes both
/// `llama-mtmd-cli` and `llama-server` without affecting non-Docling VLMs.
const GRANITE_DOCLING_V1_CHAT_TEMPLATE: &str = concat!(
    "{%- for message in messages -%}",
    "{{- '<|start_of_role|>' + message['role'] + '<|end_of_role|>' -}}",
    "{%- if message['content'] is string -%}",
    "{{- message['content'] -}}",
    "{%- else -%}",
    "{%- for part in message['content'] -%}",
    "{%- if part['type'] == 'text' or part['type'] == 'media_marker' -%}",
    "{{- part['text'] -}}",
    "{%- elif part['type'] == 'image' -%}",
    "{{- '<image>' -}}",
    "{%- endif -%}",
    "{%- endfor -%}",
    "{%- endif -%}",
    "{{- '<|end_of_text|>\\n' -}}",
    "{%- endfor -%}",
    "{%- if add_generation_prompt -%}",
    "{{- '<|start_of_role|>assistant' -}}",
    "{%- if controls -%}{{- ' ' + controls | tojson() -}}{%- endif -%}",
    "{{- '<|end_of_role|>' -}}",
    "{%- endif -%}"
);

/// Returns true when the selected GGUF appears to be IBM `granite-docling-258M` (v1),
/// which expects the `<|start_of_role|>`/`<|end_of_role|>` template and DocTags output.
pub fn is_granite_docling_v1(model: &OcrVlmModel) -> bool {
    let lower = model.display_name.to_ascii_lowercase();
    lower.contains("granite") && lower.contains("docling") && !lower.contains("v2")
}

/// Runs `llama-mtmd-cli` on a single page PNG with Granite-Docling (or any GGUF VLM).
pub fn run_vlm_cli_on_png(
    mtmd_bin: &Path,
    model: &OcrVlmModel,
    png_path: &Path,
    prompt: &str,
    cancel: &AtomicBool,
) -> Result<String> {
    let mut cmd = Command::new(mtmd_bin);
    cmd.arg("-m")
        .arg(&model.model_path)
        .arg("--mmproj")
        .arg(&model.mmproj_path)
        .arg("--image")
        .arg(png_path)
        .arg("-p")
        .arg(prompt)
        .arg("--jinja");
    if is_granite_docling_v1(model) {
        cmd.arg("--chat-template")
            .arg(GRANITE_DOCLING_V1_CHAT_TEMPLATE);
    }
    cmd.arg("-c")
        .arg("8192")
        .arg("--temp")
        .arg("0")
        .arg("--top-k")
        .arg("0")
        .arg("--top-p")
        .arg("1.0")
        .arg("--repeat-penalty")
        .arg("1.0")
        .arg("-n")
        .arg("4096")
        .arg("--log-disable")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_hidden_command(&mut cmd);

    let child = cmd
        .spawn()
        .with_context(|| format!("Failed to start '{}'", mtmd_bin.display()))?;
    let (code, stdout, stderr) = wait_child_with_cancel(child, cancel, Duration::from_secs(300))?;
    if code != 0 {
        if code == -1073741515 {
            anyhow::bail!(
                "llama-mtmd-cli is missing required .dll files (0xC0000135) — extract all .dll files from the llama.cpp zip into ocr/"
            );
        }
        let err = String::from_utf8_lossy(&stderr).trim().to_string();
        anyhow::bail!("llama-mtmd-cli exited with code {code}: {err}");
    }
    Ok(String::from_utf8_lossy(&stdout).trim().to_string())
}

/// Keeps a temporary `llama-server` instance alive across a VLM OCR job
/// so the GGUF model is loaded once with `--jinja --special` (preserving DocTags
/// special tokens) and killed deterministically on `Drop`.
pub struct LlamaServerSession {
    child: Child,
    port: u16,
    is_granite_docling: bool,
}

impl Drop for LlamaServerSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl LlamaServerSession {
    pub fn start(
        server_bin: &Path,
        model: &OcrVlmModel,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .context("Failed to reserve ephemeral localhost port for llama-server")?;
        let port = listener.local_addr()?.port();
        drop(listener);

        let is_docling_v1 = is_granite_docling_v1(model);
        let mut cmd = Command::new(server_bin);
        cmd.arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(port.to_string())
            .arg("-m")
            .arg(&model.model_path)
            .arg("--mmproj")
            .arg(&model.mmproj_path)
            .arg("--jinja");
        if is_docling_v1 {
            cmd.arg("--chat-template")
                .arg(GRANITE_DOCLING_V1_CHAT_TEMPLATE);
        }
        cmd.arg("--special")
            .arg("-c")
            .arg("8192")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        configure_hidden_command(&mut cmd);

        let mut child = cmd
            .spawn()
            .with_context(|| format!("Failed to start '{}'", server_bin.display()))?;

        // Drain stderr continuously on a background thread (keeping only the last 1 KB)
        // so the server pipe can never fill up and startup failures report real diagnostics.
        let stderr_tail = Arc::new(std::sync::Mutex::new(String::new()));
        if let Some(mut err_pipe) = child.stderr.take() {
            let tail_clone = Arc::clone(&stderr_tail);
            std::thread::spawn(move || {
                let mut buf = [0u8; 1024];
                while let Ok(n) = err_pipe.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let chunk = String::from_utf8_lossy(&buf[..n]);
                    if let Ok(mut guard) = tail_clone.lock() {
                        guard.push_str(&chunk);
                        if guard.len() > 1536 {
                            let trim_at = guard.len() - 1024;
                            let safe = guard
                                .char_indices()
                                .find(|(i, _)| *i >= trim_at)
                                .map(|(i, _)| i)
                                .unwrap_or(0);
                            guard.drain(..safe);
                        }
                    }
                }
            });
        }

        // Poll `/health` until ready (up to 60s)
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("OCR cancelled by user");
            }
            if let Some(status) = child.try_wait()? {
                std::thread::sleep(Duration::from_millis(40));
                let tail = stderr_tail
                    .lock()
                    .map(|g| g.trim().to_string())
                    .unwrap_or_default();
                if status.code() == Some(-1073741515) {
                    anyhow::bail!(
                        "llama-server is missing required .dll files (0xC0000135) — extract all .dll files from the llama.cpp zip into ocr/"
                    );
                }
                if tail.is_empty() {
                    anyhow::bail!("llama-server exited prematurely with status {status}");
                }
                anyhow::bail!("llama-server exited prematurely ({status}): {tail}");
            }
            if http_get_health(port) {
                return Ok(Self {
                    child,
                    port,
                    is_granite_docling: is_docling_v1,
                });
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("Timed out waiting for llama-server to load model");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn recognize_png(&self, png_bytes: &[u8], prompt: &str) -> Result<String> {
        let b64 = base64_encode(png_bytes);
        let escaped_prompt = json_escape(prompt);
        let stop_clause = if self.is_granite_docling {
            "\"stop\":[\"</doctag>\",\"<|end_of_text|>\"],"
        } else {
            ""
        };
        let body = format!(
            concat!(
                "{{\"model\":\"ocr\",\"temperature\":0,\"top_k\":0,\"top_p\":1.0,\"repeat_penalty\":1.0,\"max_tokens\":4096,{stop}",
                "\"messages\":[{{\"role\":\"user\",\"content\":[",
                "{{\"type\":\"image_url\",\"image_url\":{{\"url\":\"data:image/png;base64,{img}\"}}}},",
                "{{\"type\":\"text\",\"text\":\"{prompt}\"}}",
                "]}}]}}"
            ),
            stop = stop_clause,
            img = b64,
            prompt = escaped_prompt
        );

        let mut stream = TcpStream::connect(("127.0.0.1", self.port))
            .context("Failed to connect to local llama-server")?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(300)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

        let req = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            self.port,
            body.len(),
            body
        );
        stream.write_all(req.as_bytes())?;
        stream.flush()?;

        let mut resp = Vec::new();
        stream.read_to_end(&mut resp)?;
        let resp_str = String::from_utf8_lossy(&resp);
        let Some((_, json_body)) = resp_str.split_once("\r\n\r\n") else {
            anyhow::bail!("Invalid HTTP response from llama-server");
        };
        extract_chat_completion_content(json_body)
            .ok_or_else(|| anyhow::anyhow!("Could not parse content from llama-server JSON response"))
    }
}

fn http_get_health(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let req = format!(
        "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 128];
    let Ok(n) = stream.read(&mut buf) else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200")
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Minimal dependency-free extractor for OpenAI-compatible `"content":"..."` JSON field.
pub fn extract_chat_completion_content(json: &str) -> Option<String> {
    let needle = "\"content\"";
    let idx = json.find(needle)?;
    let rest = &json[idx + needle.len()..];
    let colon = rest.find(':')?;
    let after_colon = rest[colon + 1..].trim_start();
    if !after_colon.starts_with('"') {
        return None;
    }
    let mut chars = after_colon[1..].chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => {
                let esc = chars.next()?;
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'b' => out.push('\u{0008}'),
                    'f' => out.push('\u{000C}'),
                    'u' => {
                        let hex: String = (0..4).filter_map(|_| chars.next()).collect();
                        if let Ok(code) = u16::from_str_radix(&hex, 16) {
                            if let Some(ch) = char::from_u32(u32::from(code)) {
                                out.push(ch);
                            }
                        }
                    }
                    other => out.push(other),
                }
            }
            other => out.push(other),
        }
    }
    Some(out)
}

/// Converts IBM Granite-Docling **DocTags** (including `<otsl>` tables) into clean Markdown.
///
/// If the input does not contain DocTags markup (e.g., another GGUF VLM outputting
/// plain Markdown directly), returns the trimmed text unchanged.
pub fn doctags_to_markdown(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.contains("<doctag>")
        && !trimmed.contains("<text>")
        && !trimmed.contains("<otsl>")
        && !trimmed.contains("<section_header_")
        && !trimmed.contains("<loc_")
    {
        return sanitize_degenerate_vlm_output(trimmed);
    }

    // Strip any stray CLI stdout header/footer outside `<doctag>...</doctag>`.
    let scoped = if let Some(start) = trimmed.find("<doctag>") {
        let from_start = &trimmed[start..];
        if let Some(end) = from_start.rfind("</doctag>") {
            &from_start[..end + "</doctag>".len()]
        } else {
            from_start
        }
    } else {
        trimmed
    };

    // Strip spatial `<loc_123>` tokens first so tags and content are clean.
    let cleaned = strip_loc_tags(scoped);
    let mut out = Vec::<String>::new();
    let mut pos = 0usize;
    let bytes = cleaned.as_bytes();

    while pos < bytes.len() {
        let Some(rel_lt) = cleaned[pos..].find('<') else {
            let tail = cleaned[pos..].trim();
            if !tail.is_empty() {
                out.push(tail.to_string());
            }
            break;
        };
        let tag_start = pos + rel_lt;
        let Some(rel_gt) = cleaned[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + rel_gt + 1;
        let tag_inner = cleaned[tag_start + 1..tag_end - 1].trim();

        if tag_inner.starts_with('/') || tag_inner == "doctag" || tag_inner == "unordered_list" || tag_inner == "ordered_list" {
            pos = tag_end;
            continue;
        }

        let tag_name = tag_inner.split_whitespace().next().unwrap_or("");
        let close_tag = format!("</{tag_name}>");
        let (inner, next_pos) = if let Some(rel_close) = cleaned[tag_end..].find(&close_tag) {
            let c_start = tag_end + rel_close;
            (&cleaned[tag_end..c_start], c_start + close_tag.len())
        } else {
            // Tolerant fallback if model truncated before closing tag
            (&cleaned[tag_end..], cleaned.len())
        };

        let content = inner.trim();
        match tag_name {
            "title" | "section_header_level_1" => {
                if !content.is_empty() {
                    out.push(format!("# {}", strip_inline_xml(content)));
                }
            }
            "section_header_level_2" => {
                if !content.is_empty() {
                    out.push(format!("## {}", strip_inline_xml(content)));
                }
            }
            "section_header_level_3" => {
                if !content.is_empty() {
                    out.push(format!("### {}", strip_inline_xml(content)));
                }
            }
            "section_header_level_4" => {
                if !content.is_empty() {
                    out.push(format!("#### {}", strip_inline_xml(content)));
                }
            }
            "section_header_level_5" | "section_header_level_6" => {
                if !content.is_empty() {
                    out.push(format!("##### {}", strip_inline_xml(content)));
                }
            }
            "text" | "paragraph" | "footnote" | "page_header" | "page_footer" => {
                let t = strip_inline_xml(content);
                if !t.is_empty() {
                    out.push(t);
                }
            }
            "caption" => {
                let t = strip_inline_xml(content);
                if !t.is_empty() {
                    out.push(format!("*{t}*"));
                }
            }
            "list_item" => {
                let t = strip_inline_xml(content);
                if !t.is_empty() {
                    out.push(format!("- {t}"));
                }
            }
            "formula" => {
                let t = strip_inline_xml(content);
                if !t.is_empty() {
                    out.push(format!("$$\n{t}\n$$"));
                }
            }
            "code" => {
                if !content.is_empty() {
                    out.push(format!("```\n{content}\n```"));
                }
            }
            "otsl" => {
                let md_table = otsl_to_markdown_table(content);
                if !md_table.is_empty() {
                    out.push(md_table);
                }
            }
            _ => {
                let t = strip_inline_xml(content);
                if !t.is_empty() {
                    out.push(t);
                }
            }
        }
        pos = next_pos;
    }

    out.join("\n\n")
}

fn strip_loc_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find("<loc_") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx..];
        if let Some(gt) = after.find('>') {
            rest = &after[gt + 1..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn strip_inline_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .trim()
        .to_string()
}

/// Converts IBM Docling's OTSL table markup (`<fcel>`, `<ched>`, `<ecel>`, `<nl>`, etc.)
/// into a GitHub-Flavored Markdown table.
pub fn otsl_to_markdown_table(otsl: &str) -> String {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut cur_cell = String::new();
    let mut in_cell = false;

    let mut pos = 0usize;
    while pos < otsl.len() {
        if let Some(rel_lt) = otsl[pos..].find('<') {
            let text_chunk = &otsl[pos..pos + rel_lt];
            if in_cell {
                cur_cell.push_str(text_chunk);
            }
            let tag_start = pos + rel_lt;
            let Some(rel_gt) = otsl[tag_start..].find('>') else {
                break;
            };
            let tag = otsl[tag_start + 1..tag_start + rel_gt].trim();
            match tag {
                "fcel" | "ched" | "rhed" | "srow" | "ecel" | "lcel" | "ucel" | "xcel" => {
                    if in_cell {
                        cur_row.push(clean_md_cell(&cur_cell));
                        cur_cell.clear();
                    }
                    in_cell = true;
                }
                "nl" => {
                    if in_cell {
                        cur_row.push(clean_md_cell(&cur_cell));
                        cur_cell.clear();
                        in_cell = false;
                    }
                    if !cur_row.is_empty() {
                        rows.push(std::mem::take(&mut cur_row));
                    }
                }
                _ => {}
            }
            pos = tag_start + rel_gt + 1;
        } else {
            if in_cell {
                cur_cell.push_str(&otsl[pos..]);
            }
            break;
        }
    }
    if in_cell {
        cur_row.push(clean_md_cell(&cur_cell));
    }
    if !cur_row.is_empty() {
        rows.push(cur_row);
    }
    if rows.is_empty() {
        return String::new();
    }

    let col_count = rows.iter().map(Vec::len).max().unwrap_or(0);
    if col_count == 0 {
        return String::new();
    }
    for row in &mut rows {
        row.resize(col_count, String::new());
    }

    let mut md = String::new();
    // Header row
    md.push('|');
    for cell in &rows[0] {
        md.push(' ');
        md.push_str(cell);
        md.push_str(" |");
    }
    md.push('\n');
    // Separator row
    md.push('|');
    for _ in 0..col_count {
        md.push_str(" --- |");
    }
    // Body rows
    for row in rows.iter().skip(1) {
        md.push('\n');
        md.push('|');
        for cell in row {
            md.push(' ');
            md.push_str(cell);
            md.push_str(" |");
        }
    }
    md
}

fn clean_md_cell(s: &str) -> String {
    s.replace('|', "\\|")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn sanitize_degenerate_vlm_output(s: &str) -> String {
    const CONTROL_TOKENS: &[&str] = &[
        "<|im_start|>",
        "<|im_end|>",
        "<|end_of_text|>",
        "<|start_of_role|>",
        "<|end_of_role|>",
        "<end_of_utterance>",
        "<|eot_id|>",
    ];

    let mut kept: Vec<String> = Vec::new();
    let mut br_run = 0usize;
    let mut repeat_run = 0usize;
    let mut prev_norm = String::new();
    let mut meaningful = 0usize;

    for raw_line in s.lines() {
        let mut cleaned = raw_line.to_string();
        for tok in CONTROL_TOKENS {
            if cleaned.contains(tok) {
                cleaned = cleaned.replace(tok, "");
            }
        }
        let t = cleaned.trim();
        let is_br = t.eq_ignore_ascii_case("<br>")
            || t.eq_ignore_ascii_case("<br/>")
            || t.eq_ignore_ascii_case("<br />");
        if is_br {
            br_run += 1;
            if br_run <= 2 {
                kept.push(cleaned);
            }
            continue;
        }
        br_run = 0;

        if t.is_empty() {
            if !kept.last().is_some_and(|l| l.trim().is_empty()) {
                kept.push(String::new());
            }
            continue;
        }

        // Collapse runaway identical-line loops from quantized VLMs.
        if t == prev_norm {
            repeat_run += 1;
            if repeat_run >= 8 {
                continue;
            }
        } else {
            prev_norm = t.to_string();
            repeat_run = 0;
        }

        if t.chars().any(char::is_alphanumeric) {
            meaningful += 1;
        }
        kept.push(cleaned);
    }

    if meaningful == 0 {
        return String::new();
    }
    kept.join("\n").trim().to_string()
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
        doc.save(output_pdf)
            .with_context(|| format!("Failed to save '{}'", output_pdf.display()))?;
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

    doc.save(output_pdf)
        .with_context(|| format!("Failed to save searchable PDF '{}'", output_pdf.display()))?;
    Ok(injected_words)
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
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("micropdf_ocr_{}_{}", std::process::id(), ts));
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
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
        Command::new("open").arg(dir).spawn()?;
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
    fn test_doctags_to_markdown_headings_tables_and_math() {
        let raw = concat!(
            "<doctag>",
            "<section_header_level_1><loc_10><loc_20><loc_400><loc_50>Quarterly Report</section_header_level_1>",
            "<text><loc_10><loc_60><loc_400><loc_90>Revenue grew by 18%.</text>",
            "<otsl><loc_10><loc_100><loc_400><loc_200>",
            "<ched>Item<ched>Amount<nl>",
            "<fcel>Widget A<fcel>$120<nl>",
            "<fcel>Widget B<fcel>$250<nl>",
            "</otsl>",
            "<formula><loc_10><loc_210><loc_300><loc_240>E = mc^2</formula>",
            "</doctag>"
        );
        let md = doctags_to_markdown(raw);
        assert!(md.contains("# Quarterly Report"));
        assert!(md.contains("Revenue grew by 18%."));
        assert!(md.contains("| Item | Amount |"));
        assert!(md.contains("| --- | --- |"));
        assert!(md.contains("| Widget A | $120 |"));
        assert!(md.contains("$$\nE = mc^2\n$$"));
    }

    #[test]
    fn test_doctags_passthrough_plain_markdown() {
        let plain = "## Plain Heading\n\nJust regular markdown.";
        assert_eq!(doctags_to_markdown(plain), plain);
    }

    #[test]
    fn test_extract_chat_completion_content() {
        let json = r##"{"choices":[{"index":0,"message":{"role":"assistant","content":"# Hello\n\nLine \"2\""}}]}"##;
        assert_eq!(
            extract_chat_completion_content(json).as_deref(),
            Some("# Hello\n\nLine \"2\"")
        );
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
    fn test_doctags_drops_degenerate_br_loop() {
        let br_spam = "<br/>\n".repeat(512);
        assert_eq!(doctags_to_markdown(&br_spam), "");
    }

    #[test]
    fn test_doctags_drops_chatml_control_token_loop() {
        let chatml_spam = format!("<|im_end|>\n{}", "<|im_start|>\n".repeat(512));
        assert_eq!(doctags_to_markdown(&chatml_spam), "");
    }

    #[test]
    fn test_is_granite_docling_v1_detection() {
        let mk = |name: &str| OcrVlmModel {
            display_name: name.to_string(),
            model_path: PathBuf::from(format!("{name}.gguf")),
            mmproj_path: PathBuf::from("mmproj.gguf"),
            size_mb: 315,
        };
        assert!(is_granite_docling_v1(&mk("granite-docling-258M-Q4_K_M")));
        assert!(is_granite_docling_v1(&mk("Granite-Docling-258M-f16")));
        assert!(!is_granite_docling_v1(&mk("granite-docling-v2-500m-text-Q4_K_M")));
        assert!(!is_granite_docling_v1(&mk("Qwen2.5-VL-3B-Instruct")));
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
        let content_bytes = reloaded.get_page_content(pid).unwrap();
        let content_str = String::from_utf8_lossy(&content_bytes);
        // "Average" (followed 3pt later by "Balance") gets trailing space 0020.
        assert!(content_str.contains("<00410076006500720061006700650020> Tj"));
        // "Balance" (followed 53pt later by "Interest" across a column gap) has NO trailing 0020.
        assert!(content_str.contains("<00420061006C0061006E00630065> Tj"));
        assert!(!content_str.contains("<00420061006C0061006E006300650020> Tj"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
