# Third-Party Notices

MicroPDF depends on the following components. Each keeps its own license.

| Component | License | Notes |
|---|---|---|
| PDFium (`pdfium.dll` / `libpdfium`) | BSD-3-Clause (some parts Apache-2.0) | Shipped next to the executable. When you redistribute a build, include PDFium's `LICENSE` file from the pdfium-binaries archive you used. |
| pdfium-render | MIT OR Apache-2.0 | Rust bindings to PDFium |
| lopdf | MIT | PDF object editing |
| winit | Apache-2.0 | Windowing |
| softbuffer | MIT OR Apache-2.0 | CPU frame buffer |
| rfd | MIT | Native file dialogs |
| image | MIT OR Apache-2.0 | PNG/JPEG decoding |
| anyhow | MIT OR Apache-2.0 | Error handling |
| ab_glyph | Apache-2.0 | CPU TrueType font rasterizer for UI text |
| flate2 | MIT OR Apache-2.0 | Zlib decompression for embedded UI fonts |
| Liberation Sans (Latin subset) | SIL Open Font License 1.1 | Embedded UI font (`assets/ui_regular.ttf.z`, `assets/ui_bold.ttf.z`) |
| Liberation Serif (Latin subset) | SIL Open Font License 1.1 | Embedded reading serif font (`assets/book_serif_regular.ttf.z`, `assets/book_serif_bold.ttf.z`, `assets/book_serif_italic.ttf.z`) |
| Liberation Mono (Latin subset) | SIL Open Font License 1.1 | Embedded monospace code font (`assets/code_mono_regular.ttf.z`) |
| roxmltree | MIT OR Apache-2.0 | Namespace-aware XML/XHTML DOM parser for EPUB |
| hypher | MIT OR Apache-2.0 | Syllable hyphenation for justified book typography |
| argon2 | MIT OR Apache-2.0 | Pure-Rust Argon2id key derivation for portable Today vault |
| rustybuzz | MIT | Pure-Rust OpenType complex-script text shaping (Arabic & Bangla) |
| unicode-bidi | MIT OR Apache-2.0 | Unicode Bidirectional Algorithm for RTL Arabic text |
| Amiri (`assets/arabic_regular.ttf.z`) | SIL Open Font License 1.1 | Embedded classical Naskh Arabic font for Quran & RTL text |
| Kalpurush (`assets/bangla_regular.ttf.z`) | GNU GPL v2+ with Font Exception (OmicronLab) | Embedded Unicode Bangla font for Quran translations, tafsir, and UI text |
| Tanzil Quran Text — Uthmani (`assets/ampara_juz30.bin.z`, Juz 30) | Creative Commons Attribution 3.0 (CC-BY 3.0) | Copyright (C) 2007-2026 Tanzil Project (`https://tanzil.net`). Verbatim unmodified Arabic Uthmani text; Tanzil copyright notice preserved in the dataset header. |
| Marmaduke Pickthall English Quran Translation (`assets/ampara_juz30.bin.z`, Juz 30) | Public Domain | *The Meaning of the Glorious Qur'an* (1930, author died 1936), sourced via `https://tanzil.net/trans/`. Users may optionally build and import a local external pack (`ampara_juz30.bin.z` / `.txt`) via `scripts/build_quran_dataset.py` for personal Bangla/Tafsir reading. |

Run `cargo tree` for the full dependency list. Tools such as `cargo-about` can generate a complete notice file for release builds.
