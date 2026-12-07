================================================================================
                    MICROPDF v1.9.0 — PORTABLE DOCUMENT SUITE
       Ultra-Lightweight CPU-Rendered PDF, Word, Comic, EPUB, MD & LaTeX
================================================================================

PORTABLE USAGE
--------------
- Keep `micro_pdf` and `libpdfium.dylib` (macOS) / `libpdfium.so` (Linux) or
  `micro_pdf.exe` and `pdfium.dll` (Windows) together in the same folder.
- No installation, registry writes, or admin rights required!
- Double-click `micro_pdf` (or run `./micro_pdf [file]`) to launch, or
  drag-and-drop any `.pdf`, `.docx`, `.cbz`, `.epub`, `.md`, `.tex`, bookmark
  `.txt`, or `.png`/`.jpg` stamp into the window.


TOP MENU BAR, TABS & BOTTOM BAR (Zero-GPU CPU Rendered)
-------------------------------------------------------
- Unified 32px Top Bar with 8 clickable dropdown menus:
  `[ File ]  [ View ]  [ Edit ]  [ Page ]  [ Tools ]  [ Export ]  [ Favorites ]  [ Help ]`
- Click the MicroPDF logo on the top-left anytime to visit the Landing Page
  (`Help -> Landing Page: Classic / Quran (Ampara)`).
- Multi-Document Tab Bar with color-coded per-tab format badges (`PDF`, `W`,
  `CBZ`, `EP`, `MD`, `TeX`) and a clickable `★` Favorites star on each tab.
- Inactive tabs hold ZERO rendered page or thumbnail bitmaps in RAM!
  - Left-Click a tab            : Switch active tab immediately.
  - Right-Click a tab           : Close Other / Close to Right / Close All Tabs.
  - `Ctrl+Tab` / `Ctrl+Shift+Tab`: Next / Previous open tab.
  - `Ctrl+1..9`                 : Jump directly to Tab 1–9.
  - `Ctrl+W` (or `[x]`)         : Close tab (with Save / Discard / Cancel guard).
  - `Ctrl+Shift+P`              : Command Palette (fuzzy-search any action or tab).
  - `Ctrl+D`                    : Open Favorites menu & nested folders.


VIEW MODES, SCROLL FLOWS, ZOOM & EYE-CARE
-----------------------------------------
  `1` : Fit Full Page         — Fits the entire page inside the viewport.
  `2` : Fit Page Width        — Scales page width to fill the viewport.
  `3` : Fit Text Width        — Auto-trims margins to fit the text column.
  `4` : Two-Page Side-by-Side — Renders two facing pages side-by-side.
  `5` : Continuous Scroll     — Vertical page stack (or pick Single / Horizontal
                                Book / Magazine 3D Page Curl from View -> Scroll
                                or the bottom-bar scroll picker).
  `T` : Reflowable Text View  — Clean reflowed text & tables (+ Export .md/.tex).
  `Ctrl/Cmd+Wheel`, `+`, `-`  — Zoom (`25%–800%` PDF/Comic; `60%–300%` Word/EPUB/
                                MD/LaTeX). Press `0` or `Ctrl+0` to reset 100%.
  `V`                         — Cycle 6 Eye-Care Reading Modes: Normal, Paper
                                E-Ink, Warm Sepia, Sage Eye-Care, Dark Invert,
                                Night Amber.
  `F11` / `F5` / `Esc`        — Fullscreen (`F11`), Presentation (`F5`), or return
                                to Select / close modal (`Esc`).
  `Tab`                       — Toggle Thumbnail Grid (`Ctrl/Shift+Click` to
                                multi-select for batch Rotate/B&W/Extract/Delete).


NAVIGATION, SEARCH, BOOKMARKS & HELP
------------------------------------
  Right / Down / PageDown / Space : Next Page (or scroll down)
  Left / Up / PageUp              : Previous Page (or scroll up)
  Alt+Left / Alt+Right            : History Back / Forward (or Move Line in Editor)
  Home / End                      : First Page / Last Page
  G                               : Smart Jump (`5` logical, `iii` Roman, `#5`
                                    physical; works in Comic tabs too)
  B / A / L                       : Toggle Sidebar (Thumbnails / Word Nav /
                                    Outline / Bookmarks) / Add Bookmark / Import
  Ctrl+F / F3 / Shift+F3          : Persistent Find Bar across PDF, Word, EPUB,
                                    Markdown & LaTeX (`Aa` Case, `W` Whole Word)
  Ctrl+P                          : Live Print Preview (or Export Word/EPUB/MD/
                                    LaTeX to PDF)
  ? or F1                         : In-window Keyboard & Mouse Shortcuts overlay
  Help -> User Guide (How to Use) : Built-in 12-chapter offline manual (+ .txt)


ANNOTATIONS, FORMS, REDACTION & PAGE EDITING
--------------------------------------------
  Drag Text / Ctrl+C     : Multi-line text select & copy; Highlight, Underline,
                           Strikethrough, Sticky Note, Freehand Pen, Text Box,
                           Rectangle & Arrow shapes in 7 colors (right-click
                           any annotation to edit, recolor, or delete).
  Ctrl+Z / Ctrl+Y        : 24-step Undo (`Ctrl+Z`) & Redo (`Ctrl+Y` or
                           `Ctrl+Shift+Z`).
  O / S / Ctrl+Shift+S   : Open Document / Save / Save As...
  Ctrl+R                 : Rotate current (or selected thumbnail) page 90°.
  Shift+Delete           : Delete current (or selected thumbnail) page.
  Ctrl+Shift+I           : Insert Blank A4 Page after current page.
  Ctrl+Shift+K           : Convert current (or selected) page to Grayscale B&W.
  Shift+M / M            : Batch Combine PDFs (`Shift+M`) / Merge PDF (`M`).
  X                      : Split / Extract Page Range (also `Tools -> Split to
                           Single-Page PDFs...`).
  N / H / C              : Page Numbers (`N`), Header & Footer (`H`), Clear
                           Margin Zones (`C`).
  W / P                  : Detailed Watermark (`W`), Stamps & Signatures (`P`).
  U                      : Flatten & Unlock PDF.
  Ctrl+Shift+O           : Local PDF Optimizer (`Tools -> Optimize...`) — writes
                           `<name>_optimized.pdf` without modifying the original.
  Edit -> Redact / Crop  : True Black-Box Redaction (permanently strips text,
                           images, form fields & metadata) / Visual Page Crop.
  Page -> Deskew / Ruler : Matrix Page Deskew (lossless affine) / Quick Measure.


WORD (.docx), COMIC (.cbz), EPUB (.epub), MARKDOWN (.md) & LATEX (.tex)
-----------------------------------------------------------------------
  Word (.docx)           : Executive reader with Navigation Pane (`B`), `Aa`
                           typography/margins/spacing, `Ctrl+F` Find, `Ctrl+P`
                           Export to PDF.
  EPUB (.epub)           : 2-Page Open Book spread with 3D Page Curl, `Aa`
                           typography, drag-to-Highlight/Note/Copy, End-of-Book
                           1–5★ Finish log.
  Comic (.cbz)           : `R` RTL Manga, `D` Single / 2-Page Spread / Vertical
                           Strip, `F` Fit Page, `W` Fit Width, `U` Smart Upscale
                           HD, `G` Jump, `B` Thumbnail Drawer.
  MD / LaTeX Studio      : Resizable Split view (`25%–75%`), `Pop Out ↗` editor
                           window (`Dock Back`), `Ctrl+B` Bold, `Ctrl+I` Italic,
                           `Ctrl+Shift+D` Duplicate line, `Alt+Up/Down` Move
                           line, `Ctrl+/` Toggle comment, `Ctrl+S` Save, plus
                           Export to PDF / Word (.docx) / EPUB (.epub).
  Today Vault & Ampara   : `Help -> Open Today View / Password...` for the
                           encrypted personal dashboard; `Help -> Landing Page:
                           Classic / Quran (Ampara)` for the offline Juz 30
                           reader (`Arrows`/`PageUp`/`PageDown` scroll, `L`/`R`
                           step Ayah, `[T/L/R]` swap cards).
================================================================================
