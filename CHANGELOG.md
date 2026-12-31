# Changelog

## 1.9.11

### New
- **Today Dashboard Revamp — Card Color Wheel, Prayer Highlights & Forbidden Times:** Added a CPU-rendered HSV **Card Background Color Wheel** (`Good Morning` ⚙) to tint all 9 Today cards individually (with automatic Dark/Night Amber adaptation); upgraded **Prayer & Sun** to highlight the Active prayer in dark green and Next prayer in dark orange with a right-hand single-line **Forbidden Salah Times** column (`Sun Rise`, `Zawal`, `Sun Set`, live crimson highlight) and scrollable **Country** & **City** dropdowns; and added a **Hydration Daily Goal** settings modal (1–24 glasses).
- **Full-Height `[ Scratchpad | Diary ]` Segmented Toggle & `Left` / `Right` Swap:** Combined Scratchpad and Diary (renamed from *Work Diary*) into a single full-height column with a segmented header pill (also works inside the Expanded `⤢` modal) while keeping separate Scratchpad & Diary tint colors, and simplified productivity column swapping to **`Left` / `Right`**.
- **To-Do Subtasks, Clear Completed -> Archive & Pomodoro Chime:** Added inline expandable subtasks with `done/total` progress tracking (auto-completing the parent task when all subtasks are checked), archived finished tasks on **Clear completed** so they stay searchable in Calendar & Finder, and added a pure-Rust synthesized harmonic **Focus Timer completion chime** with speaker Mute toggle.
- **Screen Capture, Pagination & Direct Print for MD/LaTeX/Word:** Added **Screen Capture** under Annotate, optional pagination & direct print preview for Markdown/LaTeX/Word documents, **Fit Page Width** default for PDFs, foreground window focus on OS file-open, and reordered Preferences.
- **ISO 32000-1 PDF 1.5+ Cross-Reference Stream Incremental Save & Counter-Signing:** Full append-only incremental save and multi-signature counter-signing support for modern PDF 1.5+ Cross-Reference Stream documents.
- **Quran Full 114-Surah Pack Support & Jupyter Notebook Builder:** Stripped duplicate leading Bismillah from Ayah 1, handled Surah 1 (Al-Fatihah) and Surah 9 (At-Tawbah) Bismillah headers accurately, and added a self-contained Jupyter Notebook ([`scripts/build_quran_dataset.ipynb`](scripts/build_quran_dataset.ipynb)) + `--all-surahs` CLI flag for building a personal all-114-Surah English (Rowwad + Yusuf Ali Tafsir) & Bangla (Dr. Zakaria) offline pack.

### Improved & Upgraded
- **Modern Pure-Rust Font Stack (`harfrust 0.16`, `read-fonts 0.47`, `skrifa 0.50`):** Migrated text shaping and UI glyph rasterization/metrics off `rustybuzz`, `ttf-parser`, and `ab_glyph` onto the modern Google `fontations` pure-Rust stack.
- **Per-Element UI Font Size Auto-Cap & Start Hub Polish:** When **UI Font Size** exceeds `100%`, each UI label automatically caps at the largest font size that fits without spilling over; rearranged Start Hub's 2×2 buttons so **Favorites** sits beside **Open Document** with **New Markdown** and **New LaTeX** below.

## 1.9.10

### New
- **Whole-Table Scraping (`+ Table Recipe`) & Combined Excel Export:** Capture an entire PDF table once and reproduce it verbatim on future PDFs (with header styling, smart numeric cells, and merged-cell preservation). All normal **Field Recipes** now export combined onto one single worksheet separated by bold section banners, while each **Table Recipe** gets its own dedicated worksheet.
- **Saved Recipe Books Dropdown:** Replaced the `<` / `>` switcher in Data Scrape with a full-width dropdown for quick selection across saved recipe books.
- **Text-Only UI Font Size (`100%`–`200%`), Menubar Height (`100%`–`200%`) & Landing Page Alignment (`Top` | `Center`):** Added independent Preferences controls (dropdown + `-` / `+` / `Reset`) for scaling UI text without resizing chrome, adjusting Row 2 menubar height from its `32px` baseline up to `200%`, and vertically centering the Start Hub landing page.
- **Annotate Stroke Width Presets Up to `12 pt`:** Expanded Row 2 marking stroke presets and cycling to `1 / 2 / 3.5 / 5 / 6 / 8 / 10 / 12 pt`.

### Fixed
- **Data Scrape Crash & Multi-Part Table Accuracy:** Fixed non-transitive `sort_by` panics on highlight, swapped `ExcelTableGrid.bbox` coordinates, short-needle collision bugs, and added sub-cell token/prefix/suffix slicing with footnote-letter resilience.
- **Split Numbers in Scraped / Exported Tables:** Added geometry-aware numeric cell joining to collapse PDF kerning/Tj splits (e.g., `3 18768` -> `318768`) while preserving year pairs, multi-decimal cells, ranges, and mixed text.
- **Page-Shift Resilience for Table & Field Recipes:** Upgraded table fingerprinting (nearest title line + headers + row labels), nearest-first page search, generic row-header filtering, date/number-tolerant sentence anchors, and automatic page-shift propagation across co-located fields when content shifts pages (e.g., page 5 -> page 4 or 6).

## 1.9.9

### Fixed & Hardened
- **Password-Protected PDF Saving, Permissions & Dual-Password Preservation:** Fixed encrypted PDF saving to use `lopdf::Document::load_mem_with_options` with password (never wiping pages), preserved both reader & owner passwords and `/P` permissions on normal saves via PDFium's own output (including owner-only encrypted PDFs), added a Yes/No warning before re-encrypting when a `lopdf` rewrite is required (redaction, metadata scrub, bookmark/label edits), added PDFium post-save page-count verification before replacing any target file, and improved locked-PDF errors when signing, re-encrypting, or editing properties.
- **Large-File Disk-Backed Undo, Eviction & Rollback Integrity:** Kept full-document undo for normal files and documents with bookmarks, internal links, or AcroForm fields (preventing orphaned references); added 0-RAM disk-backed undo (`DiskUndoFile`, up to 3 temp snapshots with `drain(..=pos)` eviction, startup stale-temp sweep for dead PIDs, and `DiskSnapshot` rollback support for failed Insert PDF); and added a direct-to-temp streaming PDFium save path for large (≥ 4 MB) clean saves.
- **Digital Signatures, Counter-Signing & Incremental Save Safety:** Counter-signing reads original disk bytes verbatim (prompting to save first if edits exist); first signature writes a classic XRef table so subsequent counter-signatures in MicroPDF append cleanly; signed PDFs where incremental save cannot run prompt via Yes/No dialog before doing a full rewrite; moved the signed-PDF warning to per-tab state with a proper Yes/No dialog; reported intact signatures with expired certificates as `"Certificate expired"` instead of `"INVALID"`; and enforced strict `/ByteRange` gap verification with honest status labels.
- **Redaction Privacy & Attachment/Script Cleanup:** Ran fail-closed post-redaction deep cleanup before **Sign** and **Protect** so redacted text can never leak; recursively detected and offered to strip nested embedded attachments and JavaScript actions (including inside link/button annotations and password-protected PDFs).
- **Deep Bookmarks, >4,000 Outline Guard, Title-Only Headings & Web-Link Clicks:** Walked PDF outlines recursively (`first_child`/`next_sibling`) to preserve arbitrary nesting depth (>2 levels, indentable up to 32 levels), preserved title-only headings (no page link, blank sidebar/export label) and external URI web-link bookmarks (clicking opens the link in the browser), marked `bookmarks_dirty` on Undo/Redo bookmark changes, and guarded outlines exceeding 4,000 entries (`bookmarks_truncated`) so edits never silently truncate `/Outlines`.
- **Rotated-Page Search & Export Fallback:** Built search pre-filter and export fallback text from `text_page.segments()` instead of `text_page.all()` so 90°/270° rotated pages never miss text near page edges.
- **Session-Isolated Crash Recovery & Multi-Window Safety:** Each launch writes into a PID-tagged `session_p<pid>_<hex>/` subfolder; Dismiss and startup listing skip live windows' sessions; encrypted crash-recovery backups prompt for their password on restore; and `serde_json` updated to `1.0.157`.
- **Safe Exit & Tab Close During Background Save:** Deferred app exit and tab close while any ≥ 4 MB background PDF save job is running, fixed Discard-on-Exit confirmation, and preserved mid-save edits on locked drives.
- **EPUB, Vault, Compare & Object Editor Stability:** Fixed EPUB cover-page underflow, narrow-window `clamp`/subtraction panics, bounded cover image decoding (OOM guard), Vault password-change rollback on disk error, Compare Mode narrow-window bounds, Comic bitmap length guard, and Object Editor copy/insert undo consistency.

## 1.9.8

### New & Upgraded
- **100% Pure-Rust PKCS#12 Digital Signing & Cryptographic Verification:** Replaced the external `openssl` CLI dependency with audited pure-Rust `p12-keystore` + RFC 5652 `cms` + `x509-cert` + `rsa` + `sha2` signing and verification across Windows, macOS, and Linux.
- **True Append-Only PDF Incremental Save:** Implemented ISO 32000-1 §7.5.6 incremental updates via `lopdf::IncrementalDocument`, preserving original bytes & prior digital signatures verbatim, with automatic full-rewrite fallback after Redaction.
- **Security & Encryption Hygiene:** Upgraded `lopdf` `0.34 -> 0.48` (resolving `RUSTSEC-2026-0187`) and replaced AES-128 with audited PDF 2.0 AES-256-CBC (`V=5/R=6`).
- **Large-File Editing & Crash Resilience:** Added non-blocking background PDF save for 4+ MB files, combined 64 MB `undo_stack + redo_stack` RAM budget, and portable `micropdf_recovery/` crash-recovery autosave.
- **Cross-Platform Screen-Reader Accessibility (`accesskit` / `accesskit_winit`):** Exposes menus, tabs, toolbar controls, active PDF/document page text, modal dialogs, and `Live::Polite` status announcements to Windows Narrator/NVDA/JAWS, macOS VoiceOver, and Linux Orca with zero idle overhead when inactive.

## 1.9.7

### New
- **Docubench 5-Zone Document-Processor Workspace (Default Skin):** New default `UiSkin::Docubench` (switchable via `UI 100%` or `Preferences` between `Docubench`, `Distinct`, and `Classic`) with a 30px Row 1 + cascading `≡` App Menu, 32px center-aligned contextual Row 2 with toggle-to-close side panels, 34px Left Rail + Left Search Sidebar (`Ctrl+F`), 280px Right Contextual Inspector (0 B idle RAM), configurable 60/40 Start Hub with upfront `New Markdown (.md)` / `New LaTeX (.tex)` creation, single pinned `Today` tab with `Quran` toggle pill, transparent Header/Footer and Page Numbering stamps, and Printer/Paper dropdowns in Print Preview.
- **Data Scrape (Recipe Book — `Tools -> Data Scrape`):** Visually teach recurring sentence and table extractions (`R·C` / `Table Header` / `Auto Anchor` / `After Attr` / `Fixed Box`) on the live PDF canvas with distinct per-attribute highlight colors and multi-part composite names (`September-2026`). Manage portable `.json` Recipe Books in `micropdf_recipes/`, run single-PDF or batch extractions with confidence badges, toggle Horizontal/Vertical layout, and export styled multi-sheet `.xlsx` workbooks.

### Hardening & Reliability Fixes
- **LaTeX Parser Freeze & Stack-Overflow Guard:** Fixed infinite loop on stray closing braces (e.g., `$a}$`) and added a 64-level nesting depth cap in `src/math_render.rs`.
- **OCR Page-Preservation & Atomic Writes:** `attach_font_to_page` now clones inherited `/Parent` `/Resources` before adding the OCR font so scanned XObject images are never blanked; OCR output now saves atomically via temp-file rename.
- **Honest Signature Inspection:** Renamed `"Verify Digital Signatures"` to `"Show Signature Details"`, reading the original on-disk file bytes instead of a re-saved buffer and clearly labeling cryptographic verification status (`Covers Whole File (crypto unverified)` / `Modified After Signing`). Hid experimental `openssl`-dependent signing and no-op Incremental Save toggle until pure-Rust implementations land.
- **Enforced PDF Permission Limits:** `Protect / Encrypt PDF` now generates an OS-random 128-bit `owner_password` distinct from the `user_password`, so Print / Copy / Modify restrictions are genuinely enforced by PDF viewers.
- **Monotonic Undo Generation Tracking:** Replaced undo stack length comparison with a monotonic generation counter so `Edit -> Save -> Undo -> New Edit` always preserves the unsaved-changes indicator.
- **Unicode Metadata, South Asian Excel Parsing & Fast CRC32:** Encoded non-ASCII `/Info` metadata (including Bangla) as UTF-16BE with BOM; preserved user-edited `/Author` and `/Keywords` across normal saves; added South Asian lakh/crore grouping (`12,34,567.00`), Bangla digits (`০-৯`), accounting negatives (`(500)`), and `+` phone-number text preservation in Excel exports; switched `zip_mini` CRC-32 to `flate2::Crc`; added JSON depth guard in `src/scrape.rs`; saved EPUB book data atomically; and gated GitHub Releases on unit tests while bundling `LICENSE` and `THIRD_PARTY_NOTICES.md`.

## 1.3.0

### New
- **Printing (`Ctrl/Cmd+P`, `File -> Print...`).** Prints the document as it is in the app, so unsaved edits and redactions are what reaches the paper.
  - **Windows:** the native print dialog (page range, copies), then GDI. One page is rendered and sent per frame, so the window stays responsive; the status bar shows `Printing page 3 / 20` and `Esc` cancels. Each page is rendered at the printer's resolution in 256-row strips (about 5 MB at 600 dpi instead of about 140 MB for a whole page), fitted to the printable area, with the paper turned to match portrait or landscape pages.
  - **macOS:** a print bar at the bottom (printer, copies, page range such as `1-3,5,8-`, `F` toggles fit-to-page) that hands a temporary PDF to `lp` in the background. The temporary file is deleted as soon as `lp` has it, and also after any error.
  - Filled-in form fields are printed. Temporary print files left behind by a crash are removed the next time the app starts.
- **`Tools -> Optimize...`**: choose a preset (Smaller 150 dpi, Balanced 200 dpi, Print 300 dpi), colour, gray or black-and-white (with a warning that signatures look jagged), and whether to clean scans, in the bottom bar. Runs one image per frame with progress and `Esc` to cancel (nothing is written), shows before/after sizes, and can preview the current page first. `Z` still runs Balanced directly.

### Memory
- **Large files are no longer loaded into memory.** PDFium now reads the file on demand. On a 116 MB, 100-page scan: 50 MB after opening (was 129), 118 MB peak while scrolling (was 228), 134 MB at 400% zoom (was 274) and 188 MB in the thumbnail grid (was 301), all within the target of file size + 120 MB.
- Zoom tiles and thumbnails reuse their buffers, and each page is closed right after it is drawn, so PDFium's image cache for that page is freed.

### Fixed
- **A file overwritten by another program while open** (for example `cp other.pdf open.pdf`) could make pages you had not viewed yet show the other file's content. Such pages now show an error in the status bar instead, and auto-reload opens the new file.
- **Saving no longer rewrites a file in place.** Where the file system refuses to replace a file that is open (FAT32/exFAT USB sticks, some network shares), the app closes its own copy and tries again; if it still fails, the original is left untouched and the status bar names the saved copy next to it (`<name>.micropdf-save.pdf`). Tabs with unsaved edits of their own are never closed for this.
- **Filled-in form fields disappeared when zoomed in** above 2x the screen size.
- A page that cannot be drawn now leaves that page blank with an error in the status bar instead of skipping the whole window redraw.
- A save that failed while writing left its temporary file behind.

### Security
- **Single instance:** the token in the lock file is now 16 random bytes from the operating system (it was based on the time and process ID), and the lock file is readable only by you on macOS. Only existing `.pdf` files are opened. A program that connects and sends nothing, or too much, can no longer freeze the window; it is dropped after one frame.

### Tests
- 55 tests (plus 3 memory measurements run on demand), including: files changed, overwritten or deleted while open; saving when the file system refuses to replace an open file; printing state, page ranges, strip sizes and temporary-file cleanup without a printer; form fields in every view; single-instance abuse cases.
- `test_single_instance_socket_forwarding_under_200ms` now polls until the forwarded file opens within its existing 200 ms budget, because reads no longer block (agreed change), and also checks the file is not opened twice.
- New on-demand measurement: `ram_print_600dpi_scan_measurement`.

## 1.2.1

### New
- **Optimize (`Z`) replaces Compress.** Downsamples and re-encodes images (Balanced: 200 dpi, JPEG 70), whitens the paper and sharpens text on scanned pages while keeping ink colour, and writes `<name>_optimized.pdf`. Nothing is written if the file would not get smaller. Images are edited in place, so page content, stacking order and images shared across pages are untouched. Gray and 1-bit black-and-white modes and Smaller/Print presets exist in the engine (`OptimizeOptions`) for the upcoming Optimize menu. `OptimizeJob::step()` processes one image at a time so the UI can avoid freezing.

### Fixed
- **B/W button did nothing to colour photos.** lopdf 0.34 refuses to decompress any image stream, so the image half of B/W never ran; JPEG and ICC-profiled images were also excluded. Images are now converted through PDFium.
- **Auto-reload kept the old undo history**, so Ctrl+Z after a reload could silently restore the previous file content. The history is now cleared on reload.
- **Opening a file parsed it twice.** Page labels were read by loading the whole file again with lopdf on every open and auto-reload; they now come from PDFium.

### Tests
- The Phase 4 RAM test used a 0.93 MB "300-page scan" and subtracted an overhead figure from its readings. It now only checks cache limits. A new `ram_realistic_measurement` (run on demand) measures raw memory on a real-size scan and fails on the known zoom and grid overruns.
- New optimizer tests: whitening, signature colour, orientation, text stacking, 1-bit output, B/W on JPEG photos.

## 1.2.0

### New Features
- **Continuous Scroll (`5` key & `View -> Continuous Scroll`)**: Vertical page stack with 12 px gaps; page number follows the page at the viewport centre. Caches only visible pages ± 1 and evicts everything else immediately.
- **Cursor-Anchored Zoom (`Ctrl/Cmd + Wheel`, `+`, `-`, `0`, 25%–800%)**: Smooth zoom around the cursor position with horizontal/vertical panning. Above 2× the screen size, never allocates a full-page bitmap — renders only visible `512 × 512` tiles in a 48 MB LRU tile cache.
- **PDF Links & Navigation History (`Alt+Left` / `Alt+Right`)**: Click internal links to jump to the target page; external `http://`, `https://`, and `mailto:` links open in the OS browser after status-bar `Enter` confirmation. Shows a pointer hand cursor over links and keeps a 50-entry `(page, scroll)` back/forward history.
- **Text Selection & Copy (`Mouse Mode: Select Text`, `Ctrl/Cmd+C`)**: Default mouse mode is now `Select Text` (drag to select text with translucent blue highlight, double-click to select a word, `Ctrl/Cmd+C` to copy to the OS clipboard). Character boxes are loaded for the current page only and freed on page change. `Highlight Text` remains in the `Edit` menu.
- **Masked Password Prompt (`InputMode::PasswordPrompt`)**: Opening an encrypted PDF prompts for the password in the bottom command bar (masked with `*`, up to 3 attempts, zeroized immediately after use and never stored).
- **Session Restore & Recent Files (`micropdf.ini` & `File -> Recent`)**: Persists open tabs `(path, page, scroll, zoom, view_mode)` and the last 10 recent files in `micropdf.ini` next to the executable (falling back to the OS config folder with a status-bar notice if read-only). Launching without a file offers `Enter` to restore the previous session.
- **Single-Instance Tab Forwarding**: Launching a second `micro_pdf <file.pdf>` process forwards the file path over a local loopback socket (`127.0.0.1` with a random token in `micropdf_instance.lock`) to the running window to open as a new tab and exits in `< 200 ms`.
- **Focused Auto-Reload (LaTeX / Typst Live Preview)**: Polls the active file's modification time every 1 s while the window is focused. Automatically reloads and preserves `(page, scroll)` if there are no unsaved edits, or shows a status-bar warning if unsaved edits exist.
- **Fullscreen (`F11`) & Presentation Mode (`F5`)**: `F11` toggles borderless fullscreen with menu/tab/status bars and sidebar hidden. `F5` enters presentation mode (fullscreen, single page fit to screen, solid black background, arrows or left/right click to advance/step back, `Esc` to exit and restore view state).
- **Time-Sliced Incremental Search (`Ctrl/Cmd+F`, `Esc` to cancel)**: Searches ~8 ms of pages per frame on the main thread so 1,000+ page PDFs never freeze the UI, displaying live progress (`Searching '...' (Page X/Y)`) in the status bar and keeping only the `Vec<SearchMatch>` list in RAM.

### Memory & Review Fixes
- ** Modular Viewer Architecture**: Split `src/viewer.rs` into `src/viewer/{mod.rs, state.rs, input.rs, menu.rs, render.rs, tabs.rs, grid.rs, bookmarks.rs, statusbar.rs}`.
- **Direct BGRx In-Place Rendering**: Renders PDFium bitmaps directly into a reused `Vec<u32>` via `PdfBitmap::from_bytes` and masks the high byte in place, eliminating the intermediate `image::RgbaImage` copy on every page render.
- **Thumbnail Grid Cache Eviction**: Evicts thumbnails outside visible rows ± 1 screen and caps the thumbnail cache at 300 entries (~33 MB max).
- **Stamp Image Cap & Zero-Copy**: Downscales stamp images larger than 2,000 px on their longest side and passes `&stamp.image` by reference without cloning.
- **Clean Startup & Sidecar Discipline**: Launching with no file opens an empty window with an `"Open PDF (O)"` hint instead of creating `sample_test.pdf` on the Desktop; stopped writing `.bookmarks.txt` sidecars next to user PDFs by default; removed the destructive page-rebuild branch in `compress_doc` so bookmarks, page labels, and form fields are preserved.

## 1.1.0

### Security
- **Redaction no longer leaks image content.** v1.0 removed only text and path objects, so a scanned page kept its full image under the black box. Image pixels under the box are now painted black inside the image; rotated or undecodable images are removed whole. Form XObjects, shadings and overlapping annotations are removed too. Simple background shapes that fully enclose the box are kept.
- **Redacted documents save through a strict path:** orphaned objects are pruned, and `/Info` and page thumbnails are removed. If that cleanup fails, nothing is written.
- **PDFium is loaded only from the executable's folder** (DLL-planting fix). Dev override: `MICROPDF_PDFIUM_DIR`.
- **Flatten & Unlock asks for confirmation on signed PDFs** (press `U` twice), because it invalidates signatures.

### Reliability
- Saves are atomic (temp file + rename), so a crash or full disk can't leave a truncated PDF.
- Metadata sanitizing and Flatten & Unlock report failures instead of failing silently.
- Password-protected PDFs show a clear message.

### Memory
- Undo stacks are moved between tabs instead of deep-cloned on every tab switch.
- Undo snapshots are capped at 64 MB per tab (the newest snapshot is always kept).
- Opening a file no longer makes a full extra copy of it in RAM.

### Other
- Non-ASCII bookmark titles (e.g. Bengali) are written as UTF-16, so other readers display them correctly.
- New test: `test_redaction_leaves_no_trace`.
- Added `LICENSE` (MIT), `THIRD_PARTY_NOTICES.md`; README footprint claims corrected.
