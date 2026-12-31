# MicroPDF

**MicroPDF** is a fast, ultra-lightweight, portable **PDF, Word (`.docx`), Comic Book (`.cbz` + WebP), EPUB, Markdown & LaTeX** viewer and power editor written in Rust using [`winit`](https://crates.io/crates/winit), [`softbuffer`](https://crates.io/crates/softbuffer), [`pdfium-render`](https://crates.io/crates/pdfium-render), [`lopdf`](https://crates.io/crates/lopdf), [`image`](https://crates.io/crates/image), [`read-fonts`](https://crates.io/crates/read-fonts), [`harfrust`](https://crates.io/crates/harfrust), [`rust_xlsxwriter`](https://crates.io/crates/rust_xlsxwriter), [`pulldown-cmark`](https://crates.io/crates/pulldown-cmark), and [`docx-rs`](https://crates.io/crates/docx-rs).

**Zero GPU. Zero GUI toolkit. Zero installer.** Every menu, tab, toolbar, modal dialog, and live preview is CPU-rendered directly into the window frame buffer with minimal RAM and zero OS breadcrumbs.

---

## Screenshots (`v1.9.7` — Distinct & Docubench UI)

| EPUB Book Reader (Light · 2-Page Spread & Book Drawer) | EPUB `Aa` Typography & Reading Popover |
| :---: | :---: |
| ![EPUB Book Reader Light](docs/screenshots/01_epub_distinct_light.png) | ![EPUB Aa Typography Popover](docs/screenshots/02_epub_aa_typography_popover.png) |

| EPUB Dark Mode · 3D Hand Page Curl & Document Search | PDF Precision Studio (Light) |
| :---: | :---: |
| ![EPUB Dark 3D Page Curl and Search](docs/screenshots/03_epub_page_curl_dark.png) | ![PDF Precision Studio Light](docs/screenshots/06_pdf_distinct_light.png) |

| Markdown Split Studio (Light · Outline & Live Preview) | LaTeX Academic Studio (Dark · Numbered Equations) |
| :---: | :---: |
| ![Markdown Split Studio Light](docs/screenshots/04_markdown_studio_split.png) | ![LaTeX Academic Studio Dark](docs/screenshots/05_latex_studio_dark.png) |

---

## Download & Portable Install (`v1.9.11`)

Grab the latest portable release from **[GitHub Releases](https://github.com/azam-data/MicroPDF/releases/latest)**:

1. Download **`MicroPDF-windows-x64.zip`**, **`MicroPDF-macos-arm64.zip`** (Apple Silicon), or **`MicroPDF-macos-x64.zip`** (Intel) along with optional **`SHA256SUMS.txt`**.
2. Extract to any folder (or USB drive) — no installation or admin rights needed:
   ```text
   MicroPDF/
   ├── micro_pdf.exe          # Portable single-file executable (`micro_pdf` on macOS/Linux)
   ├── pdfium.dll             # Bundled PDFium engine (~7.8 MB; optional for non-PDF formats)
   ├── PDFIUM_LICENSE.txt     # PDFium third-party license
   ├── LICENSE                # MIT License
   ├── THIRD_PARTY_NOTICES.md # Third-party component notices
   ├── micropdf.ini           # Auto-created portable settings, favorites & history
   ├── micropdf_books.ini     # Auto-created portable EPUB highlights, notes & bookmarks
   ├── micropdf_assets/       # Auto-created portable signatures & stamps
   │   ├── signatures/
   │   └── stamps/
   ├── micropdf_recipes/      # Auto-created portable Data Scrape Recipe Books (.json)
   ├── micropdf_recovery/     # Auto-created portable crash-recovery autosave snapshots
   └── ocr/                   # Bundled portable Tesseract OCR & JBIG2 (0 idle RAM; ready out of the box)
       ├── tesseract.exe      # Single-file static PNG-only Tesseract 5 binary (~2.5 MB, 0 DLLs on Windows)
       ├── jbig2.exe          # Lossless JBIG2 encoder for Smart MRC Optimize (`jbig2` on macOS)
       └── tessdata/          # Bundled eng.traineddata + ben.traineddata (drop more anytime)
   ```
3. *(Optional)* Verify integrity on Windows PowerShell:
   ```powershell
   Get-FileHash MicroPDF-windows-x64.zip -Algorithm SHA256
   ```

> **Linux:** Build natively from source with `cargo build --release --locked` and place `libpdfium.so` from [pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) next to the `micro_pdf` binary. Non-PDF formats (Word, EPUB, Comic, Markdown, LaTeX, Today, and Quran) also launch without PDFium.

---

## What's New in v1.9.11

- **Today Dashboard Upgrade:** Per-card HSV **Card Background Color Wheel** (9 cards, auto-adapting to Dark mode), **Prayer & Sun** Active (dark green) / Next (dark orange) highlights + single-line **Forbidden Salah Times** column + scrollable Country/City dropdowns, **Hydration Daily Goal** settings, full-height **`[ Scratchpad | Diary ]`** segmented toggle with **`Left` / `Right`** column swap, **To-Do Subtasks** + **Clear completed** archiving, and a pure-Rust **Focus Timer completion chime** with Mute toggle.
- **Screen Capture, Fit-Width Default & MD/LaTeX/Word Direct Print:** Added **Screen Capture** under Annotate, optional pagination & direct print for Markdown/LaTeX/Word, **Fit Page Width** default for PDFs, foreground focus on OS file-open, per-element UI text size auto-cap, and Start Hub **Favorites** beside **Open Document**.
- **PDF 1.5+ Incremental Save & Modern Font Stack:** Added ISO 32000-1 PDF 1.5+ Cross-Reference Stream incremental save & counter-signing, migrated font shaping & rasterization to pure-Rust `harfrust 0.16` / `read-fonts 0.47` / `skrifa 0.50`, and added full 114-Surah Quran pack support with a ready-to-run Jupyter Notebook (`scripts/build_quran_dataset.ipynb`).

---

## What's New in v1.9.10

- **Whole-Table Scraping (`+ Table Recipe`) & Combined Excel Export:** Capture entire PDF tables once and reproduce them on future PDFs (each table on its own worksheet), while normal **Field Recipes** combine onto one single worksheet separated by bold section banners.
- **Saved Recipe Books Dropdown & Page-Shift Resilience:** Quick dropdown switching for saved recipe books, geometry-aware split-number cleanup (`3 18768` -> `318768`), rich table fingerprints, date/number-tolerant sentence anchors, and automatic page-shift propagation across co-located fields.
- **Text-Only UI Font Size, Menubar Height & Start Hub Alignment:** Independent Preferences controls for **UI Font Size** (`100%`–`200%`, text only), **Menubar Height** (`100%`–`200%`), **Landing Page Alignment** (`Top` | `Center`), and Annotate stroke widths up to **`12 pt`**.

---

## What's New in v1.9.9

- **Hardened Encrypted PDF Saving & Post-Save Verification:** Normal saves of password-protected PDFs preserve both reader and owner passwords plus all permission flags intact, and every save path verifies the output with PDFium before replacing the original file.
- **Large-File Disk-Backed Undo & Direct Streaming Save:** Keeps full Undo/Redo on 16 MB–200+ MB PDFs (including bookmarked, linked, and form PDFs) using 0-RAM temporary disk snapshots with automatic cleanup, plus direct-to-temp streaming saves for large clean PDFs.
- **Non-Destructive Multi-Signing & Redaction Safety:** Counter-signing preserves prior signatures verbatim (writing a classic XRef table on first signature), signed incremental-save fallbacks prompt before rewriting, expired certificates report `"Certificate expired"`, and **Sign** / **Protect** run fail-closed post-redaction deep cleanup plus optional embedded attachment/script removal.
- **Full-Depth Bookmarks, Web-Link Clicks & Rotated-Page Search:** Preserves arbitrary bookmark nesting depth (>2 levels), title-only headings, >4,000-entry outlines, and clickable web-link bookmarks; fixes text search on 90°/270° rotated pages; and hardens multi-window crash recovery (including encrypted backups).

---

## What's New in v1.9.8

- **100% Pure-Rust PKCS#12 Digital Signing & Cryptographic Verification (`File -> Sign PDF with Certificate (.pfx / .p12)...`, `File -> Verify Digital Signatures`, Security Inspector):** Replaced the legacy external `openssl` CLI dependency with audited pure-Rust `p12-keystore` + RFC 5652 `cms` + `x509-cert` + `rsa` + `sha2` signing and verification across Windows, macOS, and Linux. Verifies exact `/ByteRange` digests, gap integrity, and RSA PKCS#1 v1.5 signatures (SHA-256 / SHA-384 / SHA-512; weak SHA-1 rejected), catching single-byte tampering and clearly reporting cryptographic integrity without claiming OS CA trust-chain verification.
- **True Append-Only PDF Incremental Save (`File -> Save Mode: Incremental` & Security Inspector toggle):** Implements ISO 32000-1 §7.5.6 append-only updates via `lopdf::IncrementalDocument`, preserving original bytes and prior digital signatures verbatim, with automatic full-rewrite fallback after Redaction so redacted content is never left in prior revisions.
- **Security & Encryption Upgrade (`lopdf 0.48` + PDF 2.0 AES-256-CBC):** Upgraded `lopdf` from `0.34` to `0.48` (resolving `RUSTSEC-2026-0187`) and replaced hand-rolled AES-128 with audited PDF 2.0 AES-256-CBC (`V=5/R=6`, `AESV3`) password encryption.
- **Large-File Editing & Crash Resilience:** Added non-blocking background PDF saving for large 4+ MB files, a combined 64 MB `undo_stack + redo_stack` RAM budget, and portable `micropdf_recovery/` crash-recovery autosave with `Ctrl+K` Restore / Dismiss / Toggle commands.
- **Cross-Platform Screen-Reader Accessibility (`accesskit` / `accesskit_winit`):** Exposes menus, open tabs, toolbar controls, active PDF/document page text, modal dialogs, and `Live::Polite` status announcements to Windows Narrator/NVDA/JAWS, macOS VoiceOver, and Linux Orca with **zero idle RAM/CPU overhead** when no screen reader is active.

---

## What's New in v1.9.7

- **Data Scrape (Recipe Book) — Teach Once, Extract Sentences & Tables to Excel (`Tools -> Data Scrape`, `Ctrl+K`):** Visually teach MicroPDF how to extract recurring attributes and values from any PDF page — from sentences or detected tables (`R3·C4` / `Table Header` / `Auto Anchor` / `After Attr` / `Fixed Box`) — using distinct per-attribute live canvas highlight colors (`DN`, `A1`, `V1`, …) and multi-part composite names (`+Part` + separator, e.g., `September-2026`). Save, switch, import, or export portable `.json` Recipe Books in `micropdf_recipes/`, run on a single PDF or batch of PDFs with Green/Amber/Red confidence indicators, toggle **Horizontal** or **Vertical** layout, and export styled multi-worksheet `.xlsx` workbooks (one worksheet per Recipe).
- **Docubench 5-Zone Document-Processor Workspace (New Default UI Skin — `Docubench / Distinct / Classic`):** Launches in **`UiSkin::Docubench`** (`#[default]`, switchable anytime via the **`UI 100%`** popover or **`≡ -> Preferences`**; persisted as `ui_skin=docubench|distinct|classic` in `micropdf.ini`) with a sleek **`30px` Row 1** (cascading 9-category **`≡` App Menu**, tabs, **`UI 100%`** popover, Light/Dark toggle; **`Ctrl+K` / `Ctrl+Shift+P` Command Palette** always ready), **`32px` center-aligned contextual Row 2** (`Read / Annotate / Edit / Pages / Tools` on PDF with toggle-to-close side panels and always-visible `Save · Undo · Redo · Print` + accent `Export`, plus tailored strips for EPUB, Markdown, LaTeX, Word, and Comic), **`34px` Left Navigation Rail** (`Thumbnails`, `Bookmarks`, `Layers`, `Annotations`, and **`Ctrl+F` Left Search Sidebar** with clickable snippets), **`280px` Right Contextual Inspector** (mutually exclusive, `0 B` idle RAM across 9 panels: **Export [6 engines]**, **OCR**, **Data Scrape**, **Smart MRC Optimize**, **Edit Objects**, **Watermark [Live Preview]**, **Deskew**, **Stamps & Signatures** + full-size Signature Drawing Pad modal, and **Sign & Protect**), and contextual **Bottom Bar** (`28px` docs with **5-mode Page Flow popover** incl. `Two-Page Spread (4)` + `Text View (T)`, `22px` Start Hub, `0px` default on Today/Quran). **`Header & Footer (H)`** and **`Page Numbering (N)`** stamp with transparent backgrounds, and **Print Preview** uses clickable **Printer** and **Paper Size** dropdown menus.
- **Power Start Hub & Upfront `New Markdown (.md)` / `New LaTeX (.tex)` Creation:** Replaces the blank welcome card in Docubench with a configurable **`60/40` Hero Dropzone** (banner height `1× / 1.5× / 2.5×` in `≡ -> Preferences`, default `2.5×`, with **`Open Document (O)`**, **`New Markdown (.md)`**, **`New LaTeX (.tex)`** prompting for the save path upfront and opening in `Split` mode, **`Favorites`**, and dismissible **`Restore N tabs ×`** chip), **`2×4` Quick Workflows**, and a **`2-column` Recent Documents** grid with clickable **`★` Favorites pin**.
- **Strict Vault Stealth & Single Pinned `Today` Tab ↔ Full-Width Quran:** Keeps `Today` hidden on Row 1 until Vault unlock via **`≡ -> Unlock Personal / Vault...`**. Today View stays intact with a small **`Quran`** toggle pill beside **`Prayer & Sun`**, while Quran uses 100% viewport width with a **`← Today`** pill beside the Surah dropdown.
- **High-Fidelity PDF Optimizer & Batch Folder Workflow (`Ctrl+Shift+O`, `Tools -> Optimize / Compress PDF...`, `Batch Optimize Folder...`):** Shrink scanned and mixed PDFs without sacrificing text crispness using **Smart MRC** layer separation, **CCITT Group 4** lossless monochrome compression, **Grain/Despeckle**, **font hinting stripping**, live page preview, and a resumable batch folder runner with optional CSV savings report.
- **Direct Page-Object Editing, Image Insertion & Link Editor (`Edit -> Edit Page Objects`, `Insert Image onto Page...`, `Add Link...`):** Select text blocks, images, or vector paths with 60 FPS selection boxes, 8 resize handles (`Shift` aspect lock), rotation (`Shift` 15° snap), Arrow nudge (`1 pt` / `10 pt`), `Delete`, zero-RAM command-pattern Undo/Redo, **Rich Text Style editing** (`E`/double-click with `Tab` font, `↑`/`↓` size, `F2` color), **Copy/Paste/Duplicate (`Ctrl+C`/`V`/`D`)** across pages, **Bring to Front (`]`)**, **`Shift+Click` Multi-Select + Alignment (`L`/`C`/`R`/`T`/`M`/`B`)**, lossless JPEG/PNG/WebP/BMP insertion, and clickable URL / Page-Jump link creation.
- **Whiteout & Type Over + Annotation Polish (`Edit -> Whiteout & Type Over`, `Circle / Ellipse`, `Straight Line`):** Cover scanned/broken-font regions using median border background color sampling and type crisp replacement text on top (clearly labeled as visual cover-up, not cryptographic redaction), plus **Circle/Ellipse** and **Straight Line** (`Shift` 45° snap) annotations with guaranteed `/AP` appearance streams and **Ramer–Douglas–Peucker** freehand ink stroke smoothing.
- **Forms Builder, Dropdowns, Stroke Width & Annotations Summary (`Edit -> Form Builder`, `Cycle Stroke Width`, `Tools -> Export Annotations Summary (.md)...`):** Fill interactive AcroForm **Dropdowns / ListBoxes** alongside Text/Checkbox/Radio fields, draw new fillable **Text Fields & Checkboxes** onto any static PDF, cycle pen/shape stroke thickness (`1 / 2 / 3.5 / 5 pt`), and export a page-grouped Markdown review report of all document highlights and comments.
- **PDF Security, Unicode Metadata Editor & Signature Inspection (`File -> Edit Metadata...`, `Protect / Encrypt PDF...`, `Show Signature Details`):** Edit `/Info` Title/Author/Subject/Keywords inline with full UTF-16BE Bangla/Unicode support (preserved across normal saves), encrypt PDFs with pure-Rust **AES-256-CBC (PDF 2.0 / V=5, R=6)** open passwords and strictly enforced Print/Copy/Edit permissions (distinct OS-random owner password), and inspect embedded digital signature fields & ByteRange coverage on disk.
- **PDF Layers — Optional Content Groups (`View -> PDF Layers (Show / Hide)...`):** Inspect and toggle PDF OCG layers (CAD blueprints, maps, multi-language brochures) live with zero idle RAM, `Show All (A)` / `Hide All (H)` controls, full `Ctrl+Z` undo, and saveable default layer visibility.

## What's New in v1.9.4

- **Built-In Portable Tesseract OCR Out of the Box (`Tools -> OCR — Recognize Text...`):** Official Windows (x64) and macOS (arm64) releases now ship with portable Tesseract 5 + English (`eng`) and Bangla (`ben`) LSTM models ready to use immediately with zero external installs and zero idle RAM (Windows ships a single **2.55 MB** static PNG-only `tesseract.exe` with zero extra DLLs, keeping the full portable ZIP around **10.5 MB**; drop any additional `*.traineddata` files into `ocr/tessdata/` for more languages).
- **Two Offline OCR Workflows + Snip & OCR Region (`Tools -> Snip & OCR Region...`):**
  - **Make PDF Searchable:** Injects an invisible (`3 Tr`) Unicode `Identity-H` / `/ToUnicode` text layer directly onto the original PDF via `lopdf` so `Ctrl+F` and copy-paste work on English and Bangla scans without re-encoding page images or losing bookmarks/annotations.
  - **Extract Tables & Document:** Feeds Tesseract word boxes at 300 DPI directly into MicroPDF's deterministic table & layout engine to export clean **Markdown (`.md`)** (open in a tab or save), **Word (`.docx`)**, **Excel (`.xlsx`)**, or **Clipboard** text.
  - **Snip & OCR Region:** Drag a cyan selection box over any single table or paragraph for instant cropped OCR, with one-click `eng`, `ben`, and `eng+ben` presets and live cancel support.
- **Merged Table Header Recognition & Rendering:** Upgraded MicroPDF's column and Stream table extractors to detect full-width table banners, offset sub-headers, and side-by-side group headers (`CellMerge`), preserving merged headers without truncation across **Text View (`T`)**, **Markdown (`.md`)**, **Word (`.docx` `<w:gridSpan>`)**, **Excel (`.xlsx` `<mergeCell>`)**, and **LaTeX (`\multicolumn`)**.

## What's New in v1.9.3

- **Offline Quran (Ampara / Juz 30) Bangla Translation, Detailed Tafsir & Smooth Scrolling:** Bundled Dr. Abu Bakr Zakaria's Bangla translation & detailed Bangla Tafsir (with Surah info & Shane Nuzul, Al-Mukhtasar fallback) plus Abdullah Yusuf Ali's 1938 Public Domain English commentary directly in the offline pack, and added bounded HarfBuzz shaping + `Arc` layout caches so scrolling Bangla Translation and Tafsir panes is buttery-smooth.
- **Full-Screen To-Do Task Manager:** Added a `+` button in Today's Focus that opens a full-screen Task Details modal with Task Title, Deadline presets, 4-level Importance (`E` Emergency, `H` High, `M` Medium, `L` Low), Recurrence cycles (Daily, Weekly, Biweekly, Monthly, Quarterly, Half-Yearly, Yearly, Every N days), Task Note, and Ending Note; added Importance + Deadline sorting, time-range filters (`All / Today / This Week / Next Week / This Month / Later`), full click-to-edit updates, and note-inclusive Finder search.
- **Today View Polish — Resizable Columns, Inline Formatting & Card Controls:** Added draggable vertical column dividers between To-Do, Scratchpad, and Work Diary (saved in the encrypted vault), `B / I / U / •` formatting buttons + `Ctrl/Cmd+B/I/U` shortcuts + Enter bullet continuation with live bold/italic/underline rendering in Scratchpad, Work Diary, and Task notes, renamed **ePub Reading Momentum** and **{year} FINISHED EPUBS**, and added a minimize/collapse button to Finished EPUBs.
- **Big-PDF Open & Session-Restore Freeze Fixes:** Added a 64 KB read-ahead buffer to `ChangeGuardedFile`, bounded page-label scanning and bookmark tree loading, and deferred inactive `.pdf` tabs during session restore so they open lazily on first click with zero startup freeze or idle RAM bloat.

## What's New in v1.9.2

- **Modular Mouse Input Architecture (S5):** Split the 2,607-line `handle_window_mouse_input` handler into an 80-line priority dispatcher plus 8 focused layer methods (drag releases, blocking modals, popovers/menus, window chrome, scrollbars/modes, left sidebar, thumbnail grid/comic, and PDF canvas) with zero behavior changes and 0 compiler warnings.

## What's New in v1.9.1

- **EPUB Curated Book Font Dropdown & Deadlock Fix:** Replaced the `< / >` OS font stepper in the EPUB `Aa` popover with a clean dropdown listing installed classic book serif fonts (e.g. **Baskerville Old Face**, **Garamond**, **Georgia**, **Palatino Linotype**, **Times New Roman**) with keyboard (`↑`/`↓`/`Enter`/`Esc`) and mouse-wheel support, and fixed a mutex self-deadlock when switching EPUBs to an OS font.
- **EPUB Nested Chapter Page Breaks & Chapter Counter:** Every chapter in nested TOC trees (including Project Gutenberg / Calibre EPUBs with empty `toc.ncx` and `h1` → `h2` → `h3` chapter headings, and multi-part novels) now starts cleanly at the top of a new page, and the Book Drawer header now tracks real chapter progress instead of `Chapter 1 of 1`.
- **Today View Card Cursor & Navigation Polish:** Fixed visible caret tracking & selection highlights in the **To-Do**, **Scratchpad**, **Work Diary**, and **Card Finder** inputs, added mouse click-to-position cursor placement across all 3 cards, and added `ArrowUp`/`ArrowDown` line navigation with automatic scroll-to-caret.
- **Deep Security, Crypto & Data-Safety Hardening:** Upgraded true PDF redaction to strip underlying text operators inside redacted regions, enforced lexical relative-path confinement for local images before filesystem canonicalization, preserved symlinks & Unix permissions on atomic document saves, added settings-save retry/error notices and newer-mtime config loading, fixed Windows GDI print & DPI clipping, added ZIP CRC-32 & encryption verification, authenticated single-instance IPC ACKs, and required current-password verification before vault password changes.
- **Rendering, Typography, LaTeX/Math & Optimizer Fixes:** Improved PDF/EPUB/Markdown rendering fidelity, fixed LaTeX math alignment and macro handling, resolved modal focus/hit-test edge cases, improved Light/Dark UI contrast, and optimized CPU hot paths and idle memory footprint.

## What's New in v1.9.0

- **Unified 32px Title + Menu + Inline Toolbar Bar:** Reclaimed the top window bar by merging the clickable **MicroPDF app logo** (jumps straight to the Landing Page), top menu (`File`..`Help`), inline customizable toolbar, and custom **Minimize / Maximize / Close** controls onto a single sleek 32px chrome row with drag-to-move, double-click maximize, and 8-way edge resize on Windows/Linux (and a native transparent fullsize titlebar on macOS).
- **Crisp Small-Text Rendering & Redesigned Format Badges:** Refined CPU glyph positioning (`ascent.round()` + subtle stem-darkening for `<= 16.5px` UI text) for razor-sharp small labels, bumped Vault modal & Quran font sizes, and replaced pixelated icons with clean, color-coded **`PDF` / `W` / `EP` / `MD` / `TeX` / `CBZ`** badges on the tab bar and format rail.
- **Distraction-Free Today & Quran Chrome (`Help -> Bottom Bar in Today & Quran`):** Automatically hides the left Format Rail and Bottom Bar on the **Today** and **Quran** landing screens for maximum workspace room, with a persisted toggle in `Help -> Bottom Bar in Today & Quran` to show/hide the bottom bar anytime.
- **Today View v2 Redesign & Automatic OS-Aware Prayer DST:** Rebuilt Today View to fit cleanly at 720p @ 100% zoom with a 4-card vital strip, 4×1 Reading Momentum, task priority dropdown & sorting, scratchpad archive & clear confirmation, swappable 3-card slots (Tall-Left + stacked Middle-Top/Middle-Bottom), Select/Cut/Copy/Paste, 7-field Log Book modal, 12-month calendars, and **automatic OS-aware Daylight Saving Time** for Prayer times with a 3-way `Auto / On / Off` override.
- **Keyboard-Driven Command Palette (`Ctrl+Shift+P`):** Press `Ctrl+Shift+P` anywhere to fuzzy-search and run viewer commands, toggle modes, jump to open tabs, or launch tools without touching the mouse.
- **Non-PDF Startup Without PDFium:** Word (`.docx`), EPUB, Comic (`.cbz`), Markdown, LaTeX, Today, and Quran now launch and run cleanly even when `pdfium.dll` / `libpdfium` is not present.
- **Hybrid Open-Licensed Ampara Pack & Portable Pack Import:** Compact 24 KB built-in Quran core (**Tanzil** Uthmani Arabic, CC-BY 3.0 + **Pickthall** English, Public Domain), zero-dependency `scripts/build_quran_dataset.py`, and one-click **`Pack`** import for optional local Bangla + Tafsir packs.
- **Non-Dropping Background Jobs, Hardening & Architecture Cleanup:** Concurrent multi-job background runner with placeholder loading tabs for heavy EPUB/Word opens, 16 MB text-editor undo budget, ZIP64 & deflate-bomb guards, safe PDF shortcuts with 24-step undo, and major internal modularization (extracted pointer events, sub-state structs, and zero-clone per-tab `view`/`outline`/`history` consolidation).

## What's New in v1.8.0

- **Encrypted Pinned `Today` Tab (`micropdf_vault.enc`):** MicroPDF opens the clean Classic landing page by default with `Today` hidden and zero startup popups. Open `Help -> Open Today View / Password...` anytime to unlock (or create) your Argon2id + ChaCha20/HMAC-SHA256 encrypted daily workspace (`micropdf_vault.enc` saved next to `micropdf.ini`; wrong password silently keeps `Today` hidden). Includes a live digital clock, offline 5-time **Prayer & Sunrise/Sunset** schedule with **Mazhab** (`Shafi`/`Hanafi`), Qibla bearing & Country/City selector, **Pomodoro Focus Timer** (`Focus`/`Short`/`Long` with cycle dots), **Hydration Log** beaker, automatic **Reading Momentum** (Today/Week/Month/Year), scrollable, resizable & collapsible **Today's Focus**, **Scratchpad**, and **Work Diary** cards with **Calendar drill-down** & **Finder** search, plus a **Finished Books** list (with 1–5 star ratings & finish timestamps) & **12-Month Calendar Filter**.
- **Dual Landing Page (`Help -> Landing Page: Classic / Quran (Ampara)`):** Switch anytime between the classic Drop-a-Document welcome screen and an offline **Ampara (Juz 30)** Quran widget featuring a built-in open-licensed core (**Tanzil Project** Uthmani Arabic, CC-BY 3.0 + **Pickthall** English, Public Domain) plus one-click **`Pack`** import for optional user-built local Bangla + Tafsir packs (`scripts/build_quran_dataset.py`) using bundled **Amiri** (Arabic) and **Kalpurush** (Bangla) fonts shaped via `rustybuzz` + `unicode-bidi`, daily random Surah, Surah dropdown, **EN / বাংলা / Both** toggles, swappable **`[T]` / `[L]` / `[R]`** card slots across **Arabic**, **Translation**, and **Tafsir**, Arrow/`PageUp`/`PageDown` smooth clamped scrolling, and a **Bookmark Library**—all harmonized across all 6 Reading Modes.
- **EPUB End-of-Book Finish & 5-Star Rating Page:** Reaching the end of any `.epub` presents a synthetic End-of-Book card where you can pick a 1–5 star rating and click **Mark as Finished** to log Title, Author, Genre (`<dc:subject>`), page count, date & time, and rating straight into Today's Finished Books logbook (unlocking via password prompt if needed).
- **Theme-Synced Reading Modes & Multi-Line PDF Text Selection:** Toggling **Dark Mode** / **Light Mode** automatically pairs Dark UI with **Night Amber** and Light UI with **Paper (E-Ink)**; dragging in PDF **Select**, **Highlight**, **Underline**, or **Strikethrough** mode now follows true reading order from start character across multiple lines to end character.
- **Distinct UI Skin Default & Format Drawer Rail:** MicroPDF now launches in the **Distinct** UI skin by default (switchable anytime via `Help -> UI Skin`), and adds a sleek **Format Drawer Rail** on the far-left edge so you can filter the tab bar by **All** or any currently open format (**PDF**, **Word**, **Comic**, **EPUB**, **Markdown**, **LaTeX**) with hover tooltips.
- **CBZ Smart Upscale (`HD` / `U`), Mouse Turns & 3D Spread Curl:** Added a toggleable CPU **Catmull-Rom Bicubic + Contrast-Adaptive Sharpening (CAS)** upscaler (`HD` pill or `U` key, persisted in `micropdf.ini`) for sharper speech-bubble text and ink lines on smaller scans, plus smooth 3D spread curl and mouse-wheel page turns in `.cbz` and PDF Magazine mode.
- **EPUB Chapter Page-Break & Spread-Turn Fixes:** Single-HTML-file EPUB TOC chapters now start cleanly at the top of a new page, and unified spread pagination guarantees every mouse-wheel forward turn advances reliably.

## What's New in v1.7.0

- **Classic vs. Distinct UI Skin Across All 6 Formats (`Help -> UI Skin: Classic / Distinct`):** Preserves MicroPDF's **Classic** UI 100%, while **Distinct** mode transforms the Light/Dark palette and workspace per document type using bundled zlib-compressed SIL OFL font families (`UiSans`, `BookSerif` Regular/Bold/Italic with kerning pairs, `CodeMono`, and lazy OS serif loading):
  - **PDF**: Precision slate + cobalt blue studio palette and streamlined bottom controls, plus 3D hand **Page Curl** turns in **Magazine / Book** mode.
  - **EPUB**: Warm Apple Books / Foliate book atmosphere with chapter-per-page 2-page spreads, automatic TOC-to-sidebar deduplication, optional CPU-rendered 3D hand **Page Curl** animation, `hypher` syllable hyphenation & justification, **`Aa`** typography popover (`Book Serif`, `UI Sans`, OS serif fonts, `A-`/`A+`, **Line / Word / Para spacing**, **Narrow/Normal/Wide** presets + **`4-Side ›`** sub-menu with independent **Top, Bottom, Outer Side, Inner Spine** margin sliders, **Justify Text** toggle, **Avoid Breaking Words (-)** toggle, `2-Page Book` / `1-Page Flow`, `Curl: On/Off`, 6 paper themes), quick bottom-bar **Sidebar**, **Find**, smooth gliding scrubber & `Loc. X of Y · Z min left` chapter time-left footer, wide scrollable Book Drawer (`Contents` with `Loc X`, `Notes`, `Marks`, `• Chapter X of Y`, cover thumbnail, `(i)` details), and drag-to-Highlight / Add Note / Copy stored portably in `micropdf_books.ini`.
  - **Markdown & LaTeX**: Cool Writer/IDE (indigo) & Academic Studio (emerald-teal) palettes, active-heading **Outline / Document Structure** sidebar, live **Split** editor by default, **Code Font `A-`/`A+`** right on the editor bar plus a dedicated **`Aa`** bottom popover for independent **Preview Font**, **Code Font**, **Line / Word / Para spacing**, and 3D hand **Page Curl** in Magazine mode.
  - **Word (`.docx`) Reader**: Pure-Rust `.docx` parser (headings, styled runs, lists, tables, footnotes, embedded PNG/JPEG images) with a clean Document Cerulean palette, dedicated **Navigation Pane** heading sidebar, read-only toolbar, word/reading-time footer with **`Aa`** typography controls, Find (`Ctrl+F`), and **Export to PDF**.
  - **Comic Book (`.cbz` + WebP) Studio**: Zero-RAM-bloat seek-based `.cbz` reader decoding JPEG, PNG, and **WebP** pages on demand (bounded 32 MB / 4-page & 8 MB / 40-thumbnail LRU caches) with **Vivid Rose** gallery theater palette, `ComicInfo.xml` header drawer & thumbnail strip, **Single Page**, **2-Page Spread** (with **Cover 1st** pairing), **Vertical Strip** (webtoon), **RTL Manga (`R`)** mode, interactive RTL-aware bottom page scrubber, left/right edge-click turns, zoom/pan, and Eye-Care filters.
- **Format-Aware Menu & Persistent 50%-Fade Find Bar:** Menus and toolbar buttons inapplicable to the active format (e.g. `Page` / `Tools` / PDF edits on EPUB/Word/Comic/Markdown) automatically dim grey; **`Ctrl+F`** opens a persistent **Find in the document** bar across PDF, Word, EPUB, Markdown, and LaTeX where `Enter` steps through matches, clicking outside dims it to **50% opacity** while leaving controls interactive, and `×` (or `Esc`) closes it.
- **Per-Tab File-Type Icons (Both `Classic` & `Distinct`):** Color-coded procedural badges (**PDF**, **Word**, **Comic**, **EPUB**, **Markdown**, **LaTeX**) appear on every open tab and row in the `▾` All-Tabs overflow list.
- **Markdown & LaTeX Studio Editor (`Split` Divider & `Pop Out ↗` Window):** Resizable vertical Split divider (`25%–75%`, double-click resets `50/50`), `CodeMono` monospace font, multi-line fenced code & math highlighting, active-line & matching-bracket highlights, a one-click Formatting/Snippet bar (`B`, `I`, `Code`, `H1–H3`, `List`, `Link`, `Table` / `\section`, `\textbf`, `\emph`, `$math$`, `Equation`, `\frac`, `\sum`, plus **`A-` / `A+`** Code font size), and **`Pop Out ↗`** to edit in a dedicated second window (`Dock Back` or closing the window restores Split View) with zero idle RAM when closed. Also supports `Tab`/`Shift+Tab`, auto-pairing, `Ctrl+B`/`Ctrl+I`, `Ctrl+Shift+D`, `Alt+Up/Down`, `Ctrl+/`, and `Ctrl+S`.
- **Magazine / Book Mode with 3D Hand Page Curl (`View -> Scroll: Magazine / Book` & Bottom-Bar Scroll Picker):** Front Cover (Page 1 alone) followed by two-page open book spreads (`2–3`, `4–5`, ...) with a central spine crease, Apple Books 3D hand **Page Curl** animation, and customizable speed (`View -> Magazine Page-Turn Speed...`, `0–3000 ms`, default `450 ms`) across **PDF**, **EPUB**, **Markdown**, and **LaTeX**, plus uniform **60%–300%** zoom.
- **Export to EPUB (`.epub`):** Convert any PDF (`Export -> Export as EPUB (.epub)...`), Markdown, or LaTeX document into a spec-compliant EPUB 3 e-book with chapter splitting and clean typography.
- **Favorites Menu, Tab `★` Stars & Nested Folders (`Ctrl+D`):** Dedicated **Favorites** top menu plus a clickable `★` star inside every open tab to organize PDFs, Markdown, LaTeX, and EPUB documents into unlimited nested folders & subfolders.
- **Obfuscated Portable Config Default (`File -> Obfuscate Portable Config (micropdf.ini)`):** ChaCha20 + HMAC-SHA256 scrambling is enabled by default so `micropdf.ini` (Favorites, recent files, and session tabs) cannot be read casually in Notepad while MicroPDF still opens it without a password prompt (uses a built-in portable key; use the Today Vault for passphrase-protected encryption).
- **Markdown Math & LaTeX Equation Numbers:** Full `$...$` inline and `$$...$$` display math in Markdown, plus automatic `(1)`, `(2)` equation numbering and `\eqref`/`\ref` resolution for LaTeX `equation`/`align`/`gather` environments.
- **Complex-Graph Failsafe Guard:** Automatically scans `.tex` files before opening for unsupported vector-graph environments (`tikzpicture`, `pgfpicture`, `circuitikz`, `pspicture`, `asy`, `axis`/PGFPlots) and shows a clear warning without breaking the active tab.
- **Styled Markdown (`.md` / `.markdown`) Reader & Export (`PDF` + `.docx`):** Open Markdown files alongside PDFs via File → Open, drag-and-drop, or CLI. Features an editorial Light/Dark reading column, automatic `#`–`###` outline sidebar, GFM tables, code blocks with **Copy** button & horizontal scroll, clickable links, zoom (`Ctrl+`/`-`/`0`), live Reload, **Export to Styled PDF** (A4/Letter, repeated table headers, `Page X of Y`), and **Export to Styled Word (`.docx`)** via `docx-rs`.
- **Scrollable System Font Dropdown:** Compact, scrollable dropdown across **Watermark**, **Header & Footer**, and **Page Numbering** dialogs with mouse-wheel scrolling and automatic system font scanning via `ttf-parser`.
- **Hand Tool & Horizontal/Vertical Scrollbars (Normal & Compare Windows):** Click the **Hand** toolbar button (or **Hand** toggle in Compare Mode) to grab-and-pan zoomed pages in 2D, or drag the bottom horizontal and right vertical overlay scrollbars.
- **Full Compare Mode Viewing Modes:** Compare Two PDFs now supports **Fit Page**, **Fit Width**, **100% Actual Size**, and custom zoom (`25%–400%`) with lockstep 2D scrolling, panning, page offset, pane swap, and CPU **Visual Diff** overlay.
- **Split PDF to Single-Page PDFs:** Lossless folder export (`Tools -> Split to Single-Page PDFs...`) with All / Current / Custom Range and zero-padded `<prefix>_page_001.pdf` filenames.
- **Detailed Watermark Dialog with Live Preview (`W`):** Real-time rotated & alpha-blended preview with System Font Dropdown, size, 6 colors, `-180°..+180°` rotation (`-45°/0°/+45°` presets), opacity (`5%–100%`), Centered / Custom Position / Tiled Grid coverage, and page range.
- **Portable Stamp & Signature Manager (`P`):** Embedded freehand **Signature Pad** (Black/Blue ink, Clear, Save PNG), 5 customizable preset stamps (`APPROVED`, `CONFIDENTIAL`, `DRAFT`, `REVIEWED`, `COPY`), custom text & PNG stamps, Rename/Delete, and click-and-drag placement — stored portably in `./micropdf_assets/`.
- **Lightweight Matrix Page Deskew (`Page -> Deskew Page(s)...`):** Straighten tilted scans (`-15.0°..+15.0°`, `0.1°` step) with Draw Guideline auto-snap, alignment grid, and live preview using lossless 2D affine transforms (zero rasterization).
- **Hybrid Lattice + Stream PDF-to-Excel Engine (`Export -> Export as Excel (.xlsx)...`):** Vector gridline & thin-rectangle extraction with connected-component isolation for side-by-side tables, merged-cell detection, Stream gutter fallback, `/Rotate 90/180/270` landscape page normalization, financial comma-decimal parsing, and native desktop Microsoft Excel output via `rust_xlsxwriter`.

---

## Footprint & Memory Efficiency

PDFium reads documents on demand, inactive tabs hold zero rendered bitmaps, modals allocate nothing when closed, zoom above 2× uses a bounded 16 MB 512×512 tile LRU cache, and the thumbnail grid is capped at 300 entries.

| Raw Process RSS *(macOS release, 1920×1080, excluding ~8 MB window buffer)* | v1.2.1 | v1.3.0+ |
| :--- | :---: | :---: |
| Small text PDF: idle after open | — | **16.9 MB** |
| 116 MB, 100-page 300-dpi scan: idle after open | 129 MB | **50.6 MB** |
| Scan: peak while scrolling 50 pages | 228 MB | **118.2 MB** |
| Scan: peak at 400% zoom, panning | 274 MB | **134.4 MB** |
| Scan: peak in thumbnail grid | 301 MB | **187.8 MB** |

Printing a 20-page 600-dpi scan adds ~25 MB at peak (one decoded scan image plus one 5 MB strip).

---

## Key Features

### Reading, Navigation & UI
- **5-Zone Docubench CPU UI (Default) + `Distinct` & `Classic` Skins:** Launches in **`UiSkin::Docubench`** (`30px` Row 1 with cascading 9-category **`≡` App Menu**, tabs, **`Ctrl+K` / `Ctrl+Shift+P` Command Palette**, **`UI 100%`** popover, and unified **`Preferences`** modal; `32px` contextual Row 2; `34px` Left Rail; `280px` Right Inspector on PDF; contextual Bottom Bar), while preserving **`Distinct`** and **`Classic`** in a 3-way dropdown picker persisted in `micropdf.ini` (`ui_skin=docubench|distinct|classic`).
- **Scalable Tabs & Unsaved-Changes Guard:** Multi-tab bar with color-coded per-tab format badges (`PDF`, `W`, `CBZ`, `EP`, `MD`, `TeX`), overflow arrows, `▾` All-Tabs popover, tab right-click menu (`Close Other Tabs` / `Close Tabs to Right` / `Close All Tabs`), `Save / Discard / Cancel` guard on close, Power Start Hub (with **`New Markdown (.md)`**, **`New LaTeX (.tex)`**, Quick Workflows, Recent Documents `★` pin, and dismissible **`Restore N tabs ×`** chip), and auto-reload on external file changes.
- **Flexible Layouts & Pan/Scroll:** `FitPage` (`1`), `FitWidth` (`2`), `FitTextWidth` (`3`), `TwoPageSpread` (`4`), reflowable `TextView` (`T`), plus the **5-mode Page Flow Popover** (**Single Page**, **Continuous Vertical (`5`)**, **Continuous Horizontal**, **Two-Page Spread (`4`)**, and **Magazine / Book 3D Page Curl**), `25%–800%` cursor-centered zoom, **Hand Tool**, and draggable **Horizontal & Vertical Scrollbars**.
- **Theme-Paired Eye-Care Reading Modes (`V` / Dark Mode):** `Normal`, `Paper E-Ink` (day, auto-selected on Light UI), `Warm Sepia`, `Sage Eye-Care`, `Dark Invert`, and `Night Amber` (night, auto-selected on Dark UI), persisted in `micropdf.ini` alongside reading positions for up to 50 recent files.
- **Fast Search, Command Palette & Built-In Beginner Manual:** `Ctrl/Cmd+F` opens the **Left Search Sidebar** in Docubench (or floating search bar in Classic/Distinct) with `Aa` Case, `W` Whole Word, `F3`/`Shift+F3`, and clickable snippets; **`Ctrl+K` / `Ctrl+Shift+P`** Command Palette; `Alt+Left`/`Alt+Right` navigation history; Smart Jump (`G` — logical `5`, Roman `iii`, or physical `#5`); and a 12-chapter offline **Step-by-Step User Guide** (`Help -> User Guide (How to Use)`) with `.txt` export.

### Editing, Annotations, Forms & Security
- **Annotations & 24-Step Undo/Redo:** True reading-order multi-line text select & copy (`Ctrl+C`), Highlight, Underline, Strikethrough, Sticky Notes (with reader popover), Freehand Pen, Text Boxes, Rectangles, and Arrows in 7 colors; **right-click any annotation** to edit, recolor, or delete; `Ctrl+Z` / `Ctrl+Y` (`Ctrl+Shift+Z`) Undo/Redo.
- **Interactive PDF Forms:** Click Checkboxes, Radio Buttons, and Text Fields directly in Select mode with Undo, Save, and Print support.
- **True Black-Box Redaction & Privacy Scrubber:** Strips underlying text, images, form fields, `/Info`, and `/StructTreeRoot` on save, plus one-click metadata & XMP scrubbing (`File -> Document Properties & Privacy...`).
- **Page & Document Tools:** Thumbnail Grid (`Tab`) with `Ctrl/Shift+Click` multi-select batch Rotate / B&W / Extract / Delete, right-click insert blanks or external PDFs before/after, **Combine PDFs (`Shift+M`)**, **Split/Extract (`X`)**, **Split to Single-Page PDFs**, **Matrix Deskew** (Right Inspector in Docubench), **Quick Measure / Ruler**, **Header & Footer Profiles (`H`, centered modal)**, **Page Numbering (`N`, centered modal)**, **Detailed Watermark (`W`, Right Inspector w/ live canvas preview)**, **Stamps & Signatures (`P`, Right Inspector + full-size Signature Drawing Pad modal)**, **Bookmark Sidebar (`B`)** with Auto-Detect & `.txt` Import/Export, and **Flatten & Unlock (`U`)**.

### Export, Conversion, Printing & Optimize
- **Offline Export Suite (`Export` / Right Inspector in Docubench):** Convert to **Word (`.docx`)**, **Excel (`.xlsx`)** (Hybrid Lattice + Stream engine via `rust_xlsxwriter`), **EPUB (`.epub`)**, **Markdown (`.md`)**, **LaTeX (`.tex`)**, or **PNG/JPEG Images** (150/200/300 DPI), plus **Create PDF from Images (`File -> Create PDF from Images...`)**.
- **Live Print Preview (`Ctrl/Cmd+P`):** 10 Paper Sizes, `With Annots` / `No Annots`, Auto-Trim + `100%–200%` Print Zoom, automatic Duplex, guided **Manual 2-Sided** for any 1-sided printer, and foldable **Booklet** printing.
- **High-Fidelity PDF Optimizer (`Ctrl+Shift+O` / `Tools -> Optimize...`) & Batch Folder Optimizer (`Tools -> Batch Optimize Folder...`):** Shrinks PDFs dramatically without sacrificing text crispness — writes `<name>_optimized.pdf` (or mirrors a whole folder tree with an `optimize_report.csv` summary) without touching originals. Features **Smart MRC Scan Mode** (sharp 300 DPI 1-bit CCITT Group 4 / lossless JBIG2 text masks + automatic color layer for blue signatures, red stamps, and logos), **Grain Despeckle**, **Gradient Energy Detection (GED)** adaptive JPEG quality, pure-Rust **TrueType font hinting stripping**, automatic **signed-PDF protection**, **40 DPI visual quality verification**, and live page preview.

---

## Keyboard & Mouse Shortcuts

| Shortcut / Action | Mode | Description |
| :--- | :--- | :--- |
| **`≡` App Menu / `UI 100%`** | Any | Cascading 9-category menu, `Preferences`, 3-way Skin (`Docubench / Distinct / Classic`), Light/Dark |
| `Ctrl+K` / `Ctrl+Shift+P` | Any | Open **Command Palette** to fuzzy-search & run any command or switch open tabs |
| **Vault Stealth / Today↔Quran** | Start / Today / Quran | `≡ -> Unlock Personal / Vault...` reveals pinned `Today` & `Quran`; `Quran` pill ↔ `← Today` |
| `1` / `2` / `3` / `4` / `5` / `T` | Page View | `1` Fit Page, `2` Fit Width, `3` Fit Text, `4` Two-Page, `5` Page Flow popover, `T` Text View |
| `Ctrl/Cmd+Wheel` / `+` / `-` / `0` | Any | Zoom (`25%–800%` PDF/Comic, `60%–300%` Word/EPUB/MD/LaTeX) or reset to `100%` (`0` / `Ctrl+0`) |
| **Hand Tool** / **Scrollbars** | Normal / Compare | Click the **Hand** icon to drag-pan in 2D, or drag bottom Horizontal / right Vertical scrollbars |
| `Ctrl+Tab` / `Ctrl+1..9` / `Ctrl+W` | Any | Switch tabs, jump to tab 1–9, or close tab (with unsaved-changes guard) |
| `F11` / `F5` / `Esc` | Any | Fullscreen (`F11`), Presentation Mode (`F5`), or return to Select / close modal (`Esc`) |
| `Alt+Left` / `Alt+Right` / `Alt+Up/Down` | View / Editor | History Back/Fwd in Page View; Move current line Up/Down in `.md`/`.tex` Editor |
| **Drag** / `Aa` / `★` / **Finish** | EPUB & Word | EPUB: Drag words to Highlight/Note/Copy, End-of-Book 1–5★ Finish page; Word: Nav (`B`), `Aa`, `Ctrl+P` |
| `Up/Dn/Pg` / `L/R` / `[T/L/R]` | Quran (Full-Width) | `← Today` pill at top-left, scroll hovered pane, step Ayah (`Left`/`Right`), swap 3 cards |
| `R` / `D` / `F` / `W` / `G` / `U` / **Scrubber** | Comic (`.cbz`) | RTL Manga (`R`), 2-Page Spread (`D`), Fit Page/Width (`F`/`W`), Jump (`G`), Smart Upscale (`U`), Scrubber |
| **Split Drag** / `Aa` / `Pop Out ↗` | `.md` / `.tex` Studio | Drag Split (`25%–75%`, 2×=`50/50`); **`A-`/`A+`** Code size & **`Aa`** Preview/Spacing; **`Pop Out ↗`** window |
| `Ctrl+B` / `I` / `Shift+D` / `/` / `S` | `.md` / `.tex` Editor | Bold, Italic, Duplicate line, Toggle comment, Save directly to disk |
| **Left-Click / Drag / Right-Click** | Page View | Select/Highlight/Underline multi-line text, fill Forms, or right-click annots to Edit/Recolor/Delete |
| `Tab` / `Ctrl+Click` / `Shift+Click` | Any / Grid | Toggle Thumbnail Grid (`Tab`); multi-select thumbnails for batch actions |
| `Ctrl/Cmd+F` & `Enter` / `F3` | Any | **Left Search Sidebar** in Docubench (or Find Bar in Classic/Distinct) across 5 formats |
| `V` | Page View | Cycle 6 Eye-Care Reading Modes (`Paper E-Ink`, `Night Amber`, Sepia, Sage, Dark, Normal) |
| `W` / `P` / `N` / `H` | Normal | Watermark Inspector (`W`), Stamps Inspector (`P`), Page # Modal (`N`), Header/Footer Modal (`H`) |
| `Shift+M` / `X` / `Ctrl+Shift+O` / `U` | Any | Combine PDFs (`Shift+M`), Split/Extract (`X`), Optimize Inspector (`Ctrl+Shift+O`), Flatten (`U`) |
| `B` / `A` / `L` / `G` | Any / Normal | Left Rail (Thumbs / Bookmarks / Layers / Annots / Search) (`B`), Add (`A`), Import `.txt` (`L`), Jump (`G`) |
| `Ctrl+Shift+K` / `Ctrl+Shift+I` / `Ctrl+R` / `Shift+Delete` | Normal / Grid | Page B&W (`Ctrl+Shift+K`), Insert Blank (`Ctrl+Shift+I`), Rotate 90° (`Ctrl+R`), Delete Page (`Shift+Delete`) |
| `Ctrl+Z` / `Ctrl+Y` (`Ctrl+Shift+Z`) | Normal | Undo / Redo up to 24 steps per tab |
| `Ctrl/Cmd+P` / `O` / `S` / `Ctrl+Shift+S` | Any | Print Preview or Export (`Ctrl+P`), Open Documents (`O`), Save (`S`/`Ctrl+S`), Save As (`Ctrl+Shift+S`) |
| `?` / `F1` / `Help -> User Guide` | Any | Shortcut Sheet (`?` / `F1`) or 12-chapter Step-by-Step User Guide |

---

## Building & Testing from Source

Keep `micro_pdf.exe` and `pdfium.dll` (Windows) or `micro_pdf` and `libpdfium.dylib` / `libpdfium.so` (macOS / Linux) in the same folder. PDFium is loaded **only** from the executable directory (or `MICROPDF_PDFIUM_DIR` during development).

```bash
# Release build (macOS / Linux / Windows)
cargo build --release --locked

# Cross-compile Windows x64 from macOS / Linux
cargo xwin build --release --locked --target x86_64-pc-windows-msvc

# Run unit tests (set MICROPDF_PDFIUM_DIR if PDFium is not beside target/debug)
cargo test --locked

# Realistic memory & print RSS benchmarks
cargo test --release ram_realistic -- --ignored --nocapture --test-threads=1
cargo test --release ram_print -- --ignored --nocapture --test-threads=1
```

---

## Post-Release Roadmap (`v1.9.8+`)

Items intentionally deferred from `v1.9.7` to keep the release clean, reliable, and dependency-disciplined:

- **Pure-Rust Digital Signing & Cryptographic Verification:** *(Completed in `v1.9.8`: replaced the `openssl` CLI prototype with native pure-Rust `p12-keystore` + RFC 5652 `cms` + `rsa` + `sha2` detached signing and real ByteRange digest & RSA signature verification; re-enabled `Sign PDF (.pfx/.p12)...` and `Verify Digital Signatures` across Windows, macOS, and Linux.)*
- **True PDF Incremental Save:** *(Completed in `v1.9.8`: implemented ISO 32000-1 §7.5.6 append-only updates via `lopdf::IncrementalDocument`, preserving original bytes & prior digital signatures verbatim, with automatic full-rewrite fallback after Redaction, and re-enabled `File -> Save Mode: Incremental` + Security Inspector toggle.)*
- **Font Stack Modernization:** *(Completed: upgraded `lopdf` to `0.48` resolving `RUSTSEC-2026-0187` with PDF 2.0 AES-256 encryption, and migrated the entire font stack — complex-script shaping, font scanning, and UI glyph rasterization — from `rustybuzz` (`RUSTSEC-2026-0206`), `ttf-parser`, and `ab_glyph` to Google's unified `fontations` stack: `harfrust` + `skrifa` + `read-fonts`.)*
- **Large-File Editing & Crash Resilience:** *(Completed in `v1.9.8`: added background non-blocking save for large 4+ MB PDFs, combined 64 MB undo/redo byte budget, and portable `micropdf_recovery/` crash-recovery autosave with `Ctrl+K` Restore/Dismiss/Toggle.)*
- **Accessibility (`accesskit`):** *(Completed in `v1.9.8`: integrated cross-platform `accesskit` / `accesskit_winit` screen-reader tree for Windows UI Automation, macOS VoiceOver, and Linux AT-SPI with zero idle overhead when no screen reader is active, exposing menus, tabs, toolbar controls, active PDF/document page text, modal dialogs, and `Live::Polite` status announcements.)*

---

## Contributing & Updating the Built-In User Guide

Before contributing or opening a pull request, please read **[`AGENTS.md`](AGENTS.md)** and **[`docs/USER_GUIDE_FRAMEWORK.md`](docs/USER_GUIDE_FRAMEWORK.md)**. Any change that adds, renames, or alters user-facing features, menus, dialogs, or shortcuts **must** update the built-in beginner manual in [`src/viewer/user_guide.rs`](src/viewer/user_guide.rs) and the shortcut sheet in [`src/viewer/overlays.rs`](src/viewer/overlays.rs).

## License

MicroPDF is released under the MIT License (see [`LICENSE`](LICENSE)). Third-party components, including PDFium, retain their own licenses (see [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)).
