# Third-Party Notices

MicroPDF depends on the following components. Each keeps its own license.

| Component | License | Notes |
|---|---|---|
| PDFium (`pdfium.dll` / `libpdfium`) | BSD-3-Clause (some parts Apache-2.0) | Shipped next to the executable. When you redistribute a build, include PDFium's `LICENSE` file from the pdfium-binaries archive you used. |
| Tesseract OCR & `tessdata_fast` (`ocr/`) | Apache-2.0 | Bundled portable OCR binary and English (`eng`) + Bangla (`ben`) LSTM language models in `ocr/` (static PNG-only Windows build with `zlib` + `libpng` + `leptonica` / Homebrew macOS arm64 build; zero idle RAM when unused). |
| `jbig2enc` (`ocr/jbig2.exe` / `ocr/jbig2`) | Apache-2.0 | Bundled optional lossless JBIG2 encoder (`jbig2 -p`) for ultra-compact 300 DPI scanned text masks in Smart MRC Optimize mode; MicroPDF falls back cleanly to its built-in pure-Rust CCITT Group 4 encoder if absent. |
| Leptonica | BSD-2-Clause | Image processing library statically linked into portable `tesseract` and `jbig2` binaries. |
| pdfium-render | MIT OR Apache-2.0 | Rust bindings to PDFium |
| lopdf | MIT | PDF object editing |
| winit | Apache-2.0 | Windowing |
| softbuffer | MIT OR Apache-2.0 | CPU frame buffer |
| rfd | MIT | Native file dialogs |
| image | MIT OR Apache-2.0 | PNG/JPEG decoding |
| anyhow | MIT OR Apache-2.0 | Error handling |
| skrifa | MIT OR Apache-2.0 | OpenType font metrics and glyph outline scaler (`fontations`) for CPU text rendering |
| read-fonts | MIT OR Apache-2.0 | Zero-allocation TrueType/OpenType font table & name parser (`fontations`) |
| flate2 | MIT OR Apache-2.0 | Zlib decompression for embedded UI fonts and PDF streams |
| rust_xlsxwriter | MIT OR Apache-2.0 | Pure-Rust Excel (`.xlsx`) workbook writer for PDF table & Data Scrape export |
| pulldown-cmark | MIT | CommonMark / GitHub-Flavored Markdown parser |
| docx-rs | MIT | Pure-Rust Word (`.docx`) export |
| p12-keystore | Apache-2.0 | Pure-Rust PKCS#12 (`.p12` / `.pfx`) keystore reader |
| cms | Apache-2.0 OR MIT | Pure-Rust CMS / PKCS#7 detached signature generation and verification |
| x509-cert | Apache-2.0 OR MIT | Pure-Rust X.509 certificate parser and validator |
| rsa | MIT OR Apache-2.0 | Pure-Rust RSA PKCS#1 v1.5 signing and verification |
| sha2 | MIT OR Apache-2.0 | Pure-Rust SHA-256 / SHA-384 / SHA-512 cryptographic digests |
| sha1 | MIT OR Apache-2.0 | Legacy SHA-1 digest OID recognition for rejecting weak signatures |
| der | Apache-2.0 OR MIT | Pure-Rust ASN.1 DER encoder/decoder |
| accesskit | Apache-2.0 OR MIT | Cross-platform screen-reader accessibility tree protocol |
| accesskit_winit | Apache-2.0 OR MIT | `winit` adapter for Windows UIA, macOS NSAccessibility, and Linux AT-SPI |
| winresource | MIT | Windows `.exe` icon and version metadata embedding (build-time only) |
| Liberation Sans (Latin subset) | SIL Open Font License 1.1 | Embedded UI font (`assets/ui_regular.ttf.z`, `assets/ui_bold.ttf.z`) |
| Liberation Serif (Latin subset) | SIL Open Font License 1.1 | Embedded reading serif font (`assets/book_serif_regular.ttf.z`, `assets/book_serif_bold.ttf.z`, `assets/book_serif_italic.ttf.z`) |
| Liberation Mono (Latin subset) | SIL Open Font License 1.1 | Embedded monospace code font (`assets/code_mono_regular.ttf.z`) |
| roxmltree | MIT OR Apache-2.0 | Namespace-aware XML/XHTML DOM parser for EPUB |
| hypher | MIT OR Apache-2.0 | Syllable hyphenation for justified book typography |
| argon2 | MIT OR Apache-2.0 | Pure-Rust Argon2id key derivation for portable Today vault |
| harfrust | MIT | Pure-Rust HarfBuzz OpenType complex-script text shaping (Arabic & Bangla) |
| unicode-bidi | MIT OR Apache-2.0 | Unicode Bidirectional Algorithm for RTL Arabic text |
| Amiri (`assets/arabic_regular.ttf.z`) | SIL Open Font License 1.1 | Embedded classical Naskh Arabic font for Quran & RTL text |
| Kalpurush (`assets/bangla_regular.ttf.z`) | GNU GPL v2+ with Font Exception (OmicronLab) | Embedded Unicode Bangla font for Quran translations, tafsir, and UI text |
| Tanzil Quran Text — Uthmani (`assets/ampara_juz30.bin.z`, Juz 30) | Creative Commons Attribution 3.0 (CC-BY 3.0) | Copyright (C) 2007-2026 Tanzil Project (`https://tanzil.net`). Verbatim unmodified Arabic Uthmani text; Tanzil copyright notice preserved in the dataset header. |
| English Quran Translation — Rowwad Translation Center (`english_rwwad`, v1.0.21, Juz 30) | QuranEnc.com Terms of Use (verbatim redistribution with attribution) | Sourced from Encyclopedia of the Noble Quran (`https://quranenc.com/en/browse/english_rwwad`). Redistributed verbatim with publisher/source attribution, version number, and zero advertisements. |
| English Quran Commentary — Abdullah Yusuf Ali (Original 1934–1938 Edition, Juz 30) | Public Domain | Original pre-1938 Lahore edition commentary footnotes by Abdullah Yusuf Ali (1872–1953; Public Domain in the US and 70-year life+death jurisdictions). |
| Bangla Quran Translation & Detailed Tafsir — Dr. Abu Bakr Muhammad Zakaria (`bengali_zakaria`, Juz 30) | QuranEnc.com Terms of Use (verbatim redistribution with attribution) | Sourced from Encyclopedia of the Noble Quran (`https://quranenc.com/en/browse/bengali_zakaria`). Includes Surah introductions, historical context (*Shane Nuzul*), and detailed footnotes redistributed verbatim with attribution and zero advertisements. |
| Bangla Concise Tafsir Fallback — Al-Mukhtasar fi Tafsir al-Qur'an al-Karim (`bengali_mokhtasar`, Juz 30) | QuranEnc.com Terms of Use (verbatim redistribution with attribution) | Sourced from Encyclopedia of the Noble Quran (`https://quranenc.com/en/browse/bengali_mokhtasar`). Used for ayahs without a separate Dr. Zakaria footnote. Users may also import personal local packs via `scripts/build_quran_dataset.py`. |

Run `cargo tree` for the full dependency list. Tools such as `cargo-about` can generate a complete notice file for release builds.
