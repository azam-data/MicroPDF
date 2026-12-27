#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_icon;
mod comic;
mod config_crypto;
mod docx_reader;
mod engine;
mod epub;
mod epub_export;
mod export;
mod favorites;
mod fonts;
mod latex;
mod markdown;
mod markdown_docx;
mod markdown_pdf;
mod math_render;
mod ocr;
mod optimize;
mod optimize_ccitt;
mod optimize_fonts;
mod optimize_mrc;
mod page_edit;
mod pdf_layers;
mod pdf_security;
mod prayer_times;
mod print;
mod quran_data;
mod recovery;
mod scrape;
mod vault;
mod viewer;
mod zip_mini;

use anyhow::Result;
use engine::PdfEngine;
use std::path::PathBuf;
use std::time::Instant;

/// Generates a temporary sample PDF for `--self-test` verification only.
fn generate_self_test_pdf(engine: &PdfEngine) -> Result<PathBuf> {
    let start_time = Instant::now();
    println!("=== MicroPDF: Generating self-test PDF ===");

    let mut rand_bytes = [0u8; 8];
    let _ = config_crypto::fill_os_random(&mut rand_bytes);
    let rand_hex: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let temp_dir = std::env::temp_dir().join(format!(
        "micropdf_self_test_{}_{}",
        std::process::id(),
        rand_hex
    ));
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&temp_dir)?;
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(&temp_dir)?;
    }
    let input_pdf = temp_dir.join("self_test_input.pdf");
    let output_pdf = temp_dir.join("self_test_output.pdf");

    engine.create_sample_pdf(&input_pdf, 10)?;
    engine.add_page_numbers(&input_pdf, &output_pdf, 5)?;
    engine.add_header_footer(&output_pdf, &output_pdf, Some("MicroPDF Draft"), None, 1, 10)?;
    engine.add_watermark(&output_pdf, &output_pdf, "CONFIDENTIAL", true)?;
    engine.rotate_pages(&output_pdf, &output_pdf, &[2], 90)?;
    let _ = std::fs::remove_file(&input_pdf);
    println!("Generated {:?} in {:.2?}.", output_pdf, start_time.elapsed());
    Ok(output_pdf)
}

fn resolve_startup_pdf(engine: &PdfEngine) -> Result<(Option<PathBuf>, bool)> {
    let mut run_self_test = false;
    let mut cli_pdf: Option<PathBuf> = None;

    for arg in std::env::args_os().skip(1) {
        if arg == "--self-test" {
            run_self_test = true;
        } else if cli_pdf.is_none() {
            let candidate = PathBuf::from(&arg);
            if candidate.is_file() {
                cli_pdf = Some(candidate);
            } else {
                eprintln!("Warning: CLI path {:?} is not an existing file.", candidate);
            }
        }
    }

    if let Some(path) = cli_pdf {
        return Ok((Some(path), run_self_test));
    }

    if run_self_test {
        let generated = generate_self_test_pdf(engine)?;
        return Ok((Some(generated), true));
    }

    Ok((None, false))
}

fn verify_external_pdfs_with_load_pdf_safe(engine: &PdfEngine) {
    println!("=== Testing load_pdf_safe on local & Downloads PDFs ===");
    let mut dirs_to_scan = vec![PathBuf::from(".")];
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let mut downloads = PathBuf::from(home);
        downloads.push("Downloads");
        dirs_to_scan.push(downloads);
    }

    for dir in dirs_to_scan {
        match std::fs::read_dir(&dir) {
            Ok(entries) => {
                let mut pdf_paths: Vec<PathBuf> = entries
                    .filter_map(|e| e.ok().map(|de| de.path()))
                    .filter(|p| {
                        p.is_file()
                            && p.extension()
                                .and_then(|ext| ext.to_str())
                                .map(|ext| ext.eq_ignore_ascii_case("pdf"))
                                .unwrap_or(false)
                    })
                    .collect();
                pdf_paths.sort();

                for pdf_path in pdf_paths {
                    match engine.load_pdf_safe(&pdf_path) {
                        Ok(doc) => {
                            let pages = doc.pages().len();
                            println!("  [OK] {:?} -> {} page(s)", pdf_path, pages);
                        }
                        Err(e) => {
                            println!("  [ERR] {:?} -> {}", pdf_path, e);
                        }
                    }
                }
            }
            Err(e) => {
                println!("  [SKIP] Could not list directory {:?}: {}", dir, e);
            }
        }
    }
    println!("=========================================================");
}

fn main() -> Result<()> {
    // Single-instance check: if a supported document path is passed on the CLI and MicroPDF is
    // already running, forward the path over the local socket and exit within 200 ms before loading PDFium.
    let mut cli_doc_for_ipc: Option<PathBuf> = None;
    let mut is_self_test = false;
    for arg in std::env::args_os().skip(1) {
        if arg == "--self-test" {
            is_self_test = true;
        } else if cli_doc_for_ipc.is_none() {
            let candidate = PathBuf::from(&arg);
            if viewer::is_acceptable_forwarded_document(&candidate) {
                cli_doc_for_ipc = Some(candidate);
            }
        }
    }
    if !is_self_test {
        if let Some(ref doc_path) = cli_doc_for_ipc {
            if viewer::try_forward_to_running_instance(doc_path, None) {
                return Ok(());
            }
        }
    }

    let engine = PdfEngine::new_optional();
    let (startup_pdf, run_self_test) = resolve_startup_pdf(&engine).or_else(|e| {
        if !engine.has_pdfium() {
            #[cfg(not(test))]
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("MicroPDF — Missing PDF Engine")
                .set_description(format!(
                    "MicroPDF could not load the PDFium library required for --self-test.\n\n\
                     Make sure pdfium.dll (Windows) or libpdfium.dylib/.so is placed next to the MicroPDF executable.\n\n{e}"
                ))
                .show();
        }
        Err(e)
    })?;

    if !engine.has_pdfium() {
        let is_pdf_cli = startup_pdf
            .as_ref()
            .and_then(|p| p.extension())
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"));
        if is_pdf_cli {
            let detail = engine.pdfium_error().unwrap_or("PDFium library not found.");
            #[cfg(not(test))]
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("MicroPDF — Missing PDF Engine")
                .set_description(format!(
                    "MicroPDF could not load the PDFium library required to open PDF files.\n\n\
                     Make sure pdfium.dll (Windows) or libpdfium.dylib/.so is placed next to the MicroPDF executable.\n\n\
                     Note: Markdown, LaTeX, EPUB, Word, CBZ, Today, and Quran still work without PDFium.\n\n{detail}"
                ))
                .show();
            return Err(anyhow::anyhow!("{detail}"));
        }
    }

    if run_self_test {
        verify_external_pdfs_with_load_pdf_safe(&engine);
    }

    println!(
        "Launching MicroPDF Viewer with {:?} (Current RSS: {:.2} MB)...",
        startup_pdf,
        viewer::get_current_rss_mb().unwrap_or(0.0)
    );

    viewer::run_viewer(&engine, startup_pdf.as_deref())
}
