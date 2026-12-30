use crate::engine::PdfEngine;
use anyhow::Result;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use super::book_ui::EpubBookData;
use super::state::*;
use super::theme::DocKind;
use super::render::fill_rect_clipped;

impl<'a> PdfViewerApp<'a> {
    pub(super) fn sync_active_tab_to_slot(&mut self) {
        let saved_page_index = self.view.current_page_index;
        let saved_scroll_y = self.view.scroll_y;
        let saved_zoom_level = self.view.zoom_level;
        let was_markdown = self.is_markdown_tab();
        if self.active_tab < self.tabs.len() {
            let slot = &mut self.tabs[self.active_tab];
            if slot.pending_restore.is_some()
                && self.doc.is_none()
                && self.markdown_doc.is_none()
                && self.comic.doc.is_none()
                && self.bg_jobs.active_loading_job_id.is_none()
            {
                return;
            }
            slot.loading_job_id = self.bg_jobs.active_loading_job_id;
            slot.doc = self.doc.take();
            slot.file_path = self.file_path.clone();
            // A2-1 & A2-2: O(1) move of shared viewport, outline & history structs (zero clones, impossible to forget a field).
            slot.view = std::mem::take(&mut self.view);
            slot.grid_scroll_y = self.grid.scroll_y;
            slot.outline = std::mem::take(&mut self.outline);
            slot.history = std::mem::take(&mut self.history);
            slot.markdown_doc = self.markdown_doc.take();
            slot.md_source = self.md_source.take();
            slot.md_editor_mode = self.md_editor_mode;
            slot.comic_doc = self.comic.doc.take();
            self.md_editor = None;
            self.epub_cover_thumb = None;
            self.epub_word_rects.clear();
            self.epub_word_rects.shrink_to_fit();
            self.epub_selection_drag = None;
            self.epub_selection_pill_rect = None;
            self.comic.scrubber_drag = false;
        }
        if !self.file_path.as_os_str().is_empty() && self.bg_jobs.active_loading_job_id.is_none() {
            let path = self.file_path.clone();
            let pos = if was_markdown {
                saved_scroll_y.round().clamp(0.0, 65535.0) as u16
            } else {
                saved_page_index
            };
            self.record_last_position(&path, pos, saved_zoom_level);
        }
    }

    /// Loads per-book EPUB annotations/bookmarks and OS serif font when active tab is EPUB;
    /// releases transient EPUB caches immediately otherwise (zero idle RAM).
    pub(super) fn sync_epub_tab_resources(&mut self) {
        self.epub_cover_thumb = None;
        self.epub_word_rects.clear();
        self.epub_word_rects.shrink_to_fit();
        self.epub_selection_drag = None;
        self.epub_selection_pill_rect = None;
        self.book_info_popover = false;
        self.show_aa_popover = false;
        self.aa_margins_submenu = false;
        self.book_toc_collapsed.clear();
        self.book_toc_search = None;
        self.md_split_drag = false;
        self.epub_margin_slider_drag = None;
        self.epub_scrubber_drag = false;
        self.epub_sidebar_scrollbar_drag = false;
        self.md_image_cache.clear();
        self.md_search_matches.clear();
        self.page_turn_anim = None;
        if self.active_doc_kind() == DocKind::Epub {
            self.load_epub_book_data();
            if self.ui_skin.uses_distinct_style() {
                let _ = self.epub_prefs.font_choice.resolve_font_family();
            } else {
                super::ui_draw::set_custom_os_font(None);
            }
        } else {
            self.epub_book_data = EpubBookData::default();
            super::ui_draw::set_custom_os_font(None);
        }
        if !matches!(self.active_doc_kind(), DocKind::Markdown | DocKind::LaTeX) {
            self.close_editor_popout(false);
        } else if let Some(ref pop) = self.editor_popout {
            let fname = self.filename_display();
            pop.window.set_title(&format!("MicroPDF Editor — {fname}"));
        }
    }

    pub(super) fn clamp_md_split_ratio(ratio: f32) -> f32 {
        ratio.clamp(0.25, 0.75)
    }

    pub(super) fn active_editor_syntax(&self) -> super::text_editor::EditorSyntax {
        if Self::is_latex_path(&self.file_path) {
            super::text_editor::EditorSyntax::LaTeX
        } else {
            super::text_editor::EditorSyntax::Markdown
        }
    }

    pub(super) fn close_editor_popout(&mut self, restore_split: bool) {
        if let Some(mut pop) = self.editor_popout.take() {
            pop.surface = None;
        }
        self.pending_open_editor_popout = false;
        if restore_split && matches!(self.active_doc_kind(), DocKind::Markdown | DocKind::LaTeX) {
            self.md_editor_mode = super::text_editor::MdEditorMode::Split;
            self.ensure_md_editor_initialized();
            self.md_layout = None;
        }
        self.request_redraw();
    }

    pub(super) fn load_slot_into_active(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active_tab = index;
            let slot = &mut self.tabs[index];
            self.bg_jobs.active_loading_job_id = slot.loading_job_id;
            self.doc = slot.doc.take();
            self.markdown_doc = slot.markdown_doc.take();
            self.md_source = slot.md_source.take();
            self.md_editor_mode = slot.md_editor_mode;
            self.comic.doc = slot.comic_doc.take();
            self.comic.scrubber_drag = false;
            self.comic.sidebar_scroll = 0;
            self.md_editor = None;
            self.md_doc_gen = self.md_doc_gen.wrapping_add(1);
            self.md_layout = None;
            self.md_active_hits.clear();
            self.file_path = slot.file_path.clone();
            self.view = std::mem::take(&mut slot.view);
            self.hovered_link = None;
            self.hovered_form_field = None;
            self.last_measurement = None;
            self.grid.scroll_y = slot.grid_scroll_y;
            self.outline = std::mem::take(&mut slot.outline);
            self.history = std::mem::take(&mut slot.history);
            self.flatten_confirm_at = None;
            self.grid.selected_thumbs.clear();
            self.grid.last_thumb_anchor = None;
            self.search.query.clear();
            self.search.matches.clear();
            self.search.current_match = 0;
            self.search.incremental = None;
            self.sync_epub_tab_resources();
        }
    }

    /// Opens `path` (in the current tab or a new tab) and returns whether it opened immediately
    /// or started parsing in a background placeholder tab (R1).
    pub(super) fn open_document_with_outcome(
        &mut self,
        path: PathBuf,
        open_in_new_tab: bool,
    ) -> Result<OpenOutcome> {
        self.showing_today_tab = false;
        self.showing_quran_tab = false;
        self.showing_landing_tab = false;
        self.drop_quran_if_unused();
        let res = if open_in_new_tab && !self.tabs.is_empty() {
            self.open_document_in_new_tab_with_password(path.clone(), None)
        } else {
            self.load_document_with_password(path.clone(), None)
        };
        match res {
            Ok(outcome) => Ok(outcome),
            Err(e) if PdfEngine::is_password_error(&e) => {
                let fname = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("document.pdf")
                    .to_string();
                self.input_mode = InputMode::PasswordPrompt {
                    path,
                    password_input: String::new(),
                    attempts_left: 3,
                    open_in_new_tab: open_in_new_tab && !self.tabs.is_empty(),
                };
                self.status_notice = Some(format!(
                    "Password required to open '{fname}' (3 attempts left)"
                ));
                self.update_title_bar();
                self.request_redraw();
                Ok(OpenOutcome::Opened)
            }
            Err(e) => Err(e),
        }
    }

    /// Loads `path` into the current tab (or creates the first tab on startup).
    /// If `path` is encrypted and requires a password, enters `InputMode::PasswordPrompt` (3 attempts) instead of failing.
    pub fn load_document(&mut self, path: PathBuf) -> Result<()> {
        self.open_document_with_outcome(path, false).map(|_| ())
    }

    #[allow(dead_code)]
    pub(super) fn is_markdown_path(path: &std::path::Path) -> bool {
        super::theme::DocKind::from_path(path) == super::theme::DocKind::Markdown
    }

    pub(super) fn is_latex_path(path: &std::path::Path) -> bool {
        super::theme::DocKind::from_path(path) == super::theme::DocKind::LaTeX
    }

    pub(super) fn is_epub_path(path: &std::path::Path) -> bool {
        super::theme::DocKind::from_path(path) == super::theme::DocKind::Epub
    }

    pub(super) fn is_word_path(path: &std::path::Path) -> bool {
        super::theme::DocKind::from_path(path) == super::theme::DocKind::Word
    }

    pub(super) fn is_comic_path(path: &std::path::Path) -> bool {
        super::theme::DocKind::from_path(path) == super::theme::DocKind::Comic
    }

    pub(super) fn is_doc_reader_path(path: &std::path::Path) -> bool {
        super::theme::DocKind::from_path(path).is_reflowable()
    }

    fn markdown_headings_to_bookmarks(doc: &crate::markdown::MarkdownDoc) -> Vec<crate::engine::Bookmark> {
        doc.headings
            .iter()
            .map(|h| crate::engine::Bookmark {
                serial: String::new(),
                title: h.title.clone(),
                logical_page: format!("H{}", h.level),
                page_index: h.block_idx,
                level: h.level.saturating_sub(1),
                uri: None,
            })
            .collect()
    }

    pub(super) fn sync_markdown_from_editor(&mut self) {
        let Some(ref ed) = self.md_editor else { return };
        let new_src = ed.to_text();
        let fallback = self
            .file_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Markdown");
        let parsed = if Self::is_latex_path(&self.file_path) {
            crate::latex::parse_latex(&new_src, fallback, self.file_path.parent())
        } else {
            crate::markdown::parse_markdown(&new_src, fallback)
        };
        let bms = Self::markdown_headings_to_bookmarks(&parsed);
        self.md_source = Some(new_src);
        self.markdown_doc = Some(parsed);
        self.md_doc_gen = self.md_doc_gen.wrapping_add(1);
        self.md_layout = None;
        self.outline.bookmarks = bms;
        if let Some(sel) = self.outline.selected_bookmark {
            if sel >= self.outline.bookmarks.len() {
                self.outline.selected_bookmark = self.outline.bookmarks.len().checked_sub(1);
            }
        }
        self.history.has_unsaved_edits = true;
        if self.active_tab < self.tabs.len() {
            self.tabs[self.active_tab].history.has_unsaved_edits = true;
            self.tabs[self.active_tab].outline.bookmarks = self.outline.bookmarks.clone();
        }
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn save_active_markdown(&mut self) {
        if !self.is_markdown_tab()
            || self.file_path.as_os_str().is_empty()
            || Self::is_epub_path(&self.file_path)
            || Self::is_word_path(&self.file_path)
        {
            return;
        }
        let text = if let Some(ref ed) = self.md_editor {
            let s = ed.to_text();
            self.md_source = Some(s.clone());
            s
        } else {
            self.md_source.clone().unwrap_or_default()
        };
        match crate::engine::PdfEngine::write_atomic(&self.file_path, text.as_bytes()) {
            Ok(()) => {
                let mtime = Self::read_file_mtime(&self.file_path);
                self.history.has_unsaved_edits = false;
                self.history.last_file_mtime = mtime;
                if self.active_tab < self.tabs.len() {
                    self.tabs[self.active_tab].history.has_unsaved_edits = false;
                    self.tabs[self.active_tab].history.last_file_mtime = mtime;
                }
                self.clear_active_tab_recovery();
                let fname = self
                    .file_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("document.md");
                self.status_notice = Some(format!("Saved '{fname}'"));
            }
            Err(e) => {
                self.status_notice = Some(format!("Save failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn reload_active_markdown(&mut self, force: bool) -> bool {
        if !self.is_markdown_tab() || self.file_path.as_os_str().is_empty() {
            return false;
        }
        if !force && self.history.has_unsaved_edits {
            return false;
        }
        let fallback = self
            .file_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Document");
        let is_epub = Self::is_epub_path(&self.file_path);
        let is_word = Self::is_word_path(&self.file_path);
        let is_tex = Self::is_latex_path(&self.file_path);

        let (raw_opt, parsed) = if is_epub {
            let Ok(bytes) = std::fs::read(&self.file_path) else {
                return false;
            };
            match crate::epub::parse_epub_bytes(&bytes, fallback) {
                Ok(doc) => (None, doc),
                Err(e) => {
                    self.status_notice = Some(format!("Cannot reload '{fallback}': {e}"));
                    self.request_redraw();
                    return false;
                }
            }
        } else if is_word {
            let Ok(bytes) = std::fs::read(&self.file_path) else {
                return false;
            };
            match crate::docx_reader::parse_docx_bytes(&bytes, fallback) {
                Ok(doc) => (None, doc),
                Err(e) => {
                    self.status_notice = Some(format!("Cannot reload '{fallback}': {e}"));
                    self.request_redraw();
                    return false;
                }
            }
        } else {
            let Ok(raw) = std::fs::read_to_string(&self.file_path) else {
                return false;
            };
            if is_tex {
                if let Some(kind) = crate::latex::check_latex_complex_graphs(&raw) {
                    self.status_notice = Some(format!(
                        "Cannot reload '{fallback}': contains complex LaTeX graphs ({kind}) not supported in portable mode."
                    ));
                    self.request_redraw();
                    return false;
                }
            }
            let doc = if is_tex {
                crate::latex::parse_latex(&raw, fallback, self.file_path.parent())
            } else {
                crate::markdown::parse_markdown(&raw, fallback)
            };
            (Some(raw), doc)
        };
        let bms = Self::markdown_headings_to_bookmarks(&parsed);
        let mtime = Self::read_file_mtime(&self.file_path);

        self.md_source = raw_opt;
        self.md_editor = None;
        self.history.has_unsaved_edits = false;
        self.markdown_doc = Some(parsed);
        self.md_doc_gen = self.md_doc_gen.wrapping_add(1);
        self.md_layout = None;
        self.outline.bookmarks = bms;
        self.outline.selected_bookmark = if self.outline.bookmarks.is_empty() { None } else { Some(0) };
        self.history.last_file_mtime = mtime;
        if self.active_tab < self.tabs.len() {
            self.tabs[self.active_tab].history.last_file_mtime = mtime;
            self.tabs[self.active_tab].outline.bookmarks = self.outline.bookmarks.clone();
            self.tabs[self.active_tab].history.has_unsaved_edits = false;
        }
        self.status_notice = Some(if is_epub {
            "Reloaded EPUB document".to_string()
        } else if is_word {
            "Reloaded Word document".to_string()
        } else if is_tex {
            "Reloaded LaTeX document".to_string()
        } else {
            "Reloaded Markdown document".to_string()
        });
        self.update_title_bar();
        self.request_redraw();
        true
    }

    fn should_use_bg_open(&self, is_epub: bool, is_word: bool) -> bool {
        if !(is_epub || is_word) {
            return false;
        }
        #[cfg(test)]
        if self.bg_jobs.force_bg_open_in_tests {
            return true;
        }
        self.event_loop_proxy.is_some()
    }

    fn load_markdown_document(&mut self, path: PathBuf, new_tab: bool) -> Result<OpenOutcome> {
        let fallback = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Document")
            .to_string();
        let is_epub = Self::is_epub_path(&path);
        let is_word = Self::is_word_path(&path);
        let is_tex = Self::is_latex_path(&path);

        if self.should_use_bg_open(is_epub, is_word) {
            let tab_id = self.alloc_tab_id();
            let path_bg = path.clone();
            let label = if is_epub {
                format!("Opening EPUB '{fallback}'")
            } else {
                format!("Opening Word '{fallback}'")
            };
            let job_id = self.spawn_background_job(label, move || {
                let mtime = Self::read_file_mtime(&path_bg);
                let parsed = std::fs::read(&path_bg)
                    .map_err(anyhow::Error::from)
                    .and_then(|bytes| {
                        if is_epub {
                            crate::epub::parse_epub_bytes(&bytes, &fallback)
                        } else {
                            crate::docx_reader::parse_docx_bytes(&bytes, &fallback)
                        }
                    });
                match parsed {
                    Ok(doc) => BackgroundJobResult::ParsedDocumentReady {
                        tab_id,
                        path: path_bg,
                        doc,
                        mtime,
                    },
                    Err(e) => BackgroundJobResult::ParsedDocumentFailed {
                        tab_id,
                        path: path_bg,
                        error: e.to_string(),
                    },
                }
            });
            // Never overwrite an existing tab asynchronously (R1): reserve a dedicated placeholder tab.
            self.reserve_loading_markdown_tab(tab_id, job_id, path);
            return Ok(OpenOutcome::LoadingInBackground);
        }

        let (raw_opt, parsed) = if is_epub {
            let bytes = std::fs::read(&path)?;
            let doc = crate::epub::parse_epub_bytes(&bytes, &fallback)?;
            (None, doc)
        } else if is_word {
            let bytes = std::fs::read(&path)?;
            let doc = crate::docx_reader::parse_docx_bytes(&bytes, &fallback)?;
            (None, doc)
        } else {
            let raw = std::fs::read_to_string(&path)?;
            if is_tex {
                if let Some(kind) = crate::latex::check_latex_complex_graphs(&raw) {
                    return Err(anyhow::anyhow!(
                        "Cannot open '{fallback}': contains complex LaTeX graphs ({kind}) not supported in portable mode."
                    ));
                }
            }
            let doc = if is_tex {
                crate::latex::parse_latex(&raw, &fallback, path.parent())
            } else {
                crate::markdown::parse_markdown(&raw, &fallback)
            };
            (Some(raw), doc)
        };
        let file_mtime = Self::read_file_mtime(&path);
        self.attach_parsed_markdown_document(path, new_tab, raw_opt, parsed, file_mtime);
        Ok(OpenOutcome::Opened)
    }

    /// Immediately reserves a placeholder `DocumentTab` for an asynchronous EPUB/Word open so
    /// tab order is preserved and concurrent opens never clobber an active document (R1).
    fn reserve_loading_markdown_tab(&mut self, tab_id: u64, job_id: u64, path: PathBuf) {
        if !self.tabs.is_empty() {
            self.sync_active_tab_to_slot();
        }
        self.invalidate_page_caches();
        self.grid.thumbnail_cache.clear();
        self.grid.thumbnail_cache.shrink_to_fit();
        self.doc = None;
        self.markdown_doc = None;
        self.md_source = None;
        self.md_editor = None;
        self.md_layout = None;
        self.md_active_hits.clear();
        self.comic.doc = None;
        self.bg_jobs.active_loading_job_id = Some(job_id);
        self.file_path = path.clone();
        self.view.current_page_index = 0;
        self.view.view_mode = ViewMode::FitWidth;
        self.view.last_page_view_mode = ViewMode::FitWidth;
        self.view.zoom_level = 1.0;
        self.view.pan_x = 0.0;
        self.view.scroll_y = 0.0;
        self.view.scroll_x = 0.0;
        self.view.nav_back_stack.clear();
        self.view.nav_forward_stack.clear();
        self.hovered_link = None;
        self.hovered_form_field = None;
        self.last_measurement = None;
        self.compare_mode = None;
        self.deskew_bar = None;
        self.outline.roman_end = 0;
        self.outline.skip_pages = 0;
        self.history.bw_pages.clear();
        self.history.undo_stack.clear();
        self.history.redo_stack.clear();
        self.history.undo_generation = 0;
        self.history.saved_undo_generation = 0;
        self.history.redacted = false;
        self.history.has_unsaved_edits = false;
        self.history.last_file_mtime = None;
        self.flatten_confirm_at = None;
        self.input_mode = InputMode::Normal;
        self.drag_start = None;
        self.grid.drag_page = None;
        self.grid.selected_thumbs.clear();
        self.grid.last_thumb_anchor = None;
        self.grid.scroll_y = 0.0;
        self.search.query.clear();
        self.search.matches.clear();
        self.search.current_match = 0;
        self.search.incremental = None;
        self.outline.bookmarks.clear();
        self.outline.selected_bookmark = None;
        self.outline.bookmark_scroll_y = 0;
        self.md_editor_mode = super::text_editor::MdEditorMode::Preview;

        let slot = DocumentTab {
            tab_id,
            loading_job_id: Some(job_id),
            pending_restore: None,
            doc: None,
            file_path: path,
            view: TabViewportState {
                view_mode: ViewMode::FitWidth,
                last_page_view_mode: ViewMode::FitWidth,
                scroll_mode: self.view.scroll_mode,
                ..TabViewportState::default()
            },
            grid_scroll_y: 0.0,
            outline: TabBookmarksState {
                roman_end: 0,
                skip_pages: 0,
                bookmarks: Vec::new(),
                selected_bookmark: None,
                bookmark_scroll_y: 0,
                ..TabBookmarksState::default()
            },
            history: TabHistoryState {
                undo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                redo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                undo_generation: 0,
                saved_undo_generation: 0,
                next_undo_generation: 0,
                redacted: false,
                has_unsaved_edits: false,
                last_file_mtime: None,
                bw_pages: HashSet::new(),
                ..TabHistoryState::default()
            },
            markdown_doc: None,
            md_source: None,
            md_editor_mode: super::text_editor::MdEditorMode::Preview,
            comic_doc: None,
        };
        self.tabs.push(slot);
        self.active_tab = self.tabs.len() - 1;
        self.ensure_active_tab_scrolled_into_view();
        self.update_title_bar();
        self.request_redraw();
    }

    /// Populates a reserved loading tab once its background EPUB/Word parse completes (R1).
    /// If the user closed the tab while loading, the result is discarded safely.
    /// If another tab is currently active, only the target slot is populated — active edits are untouched.
    pub(super) fn complete_loading_markdown_tab(
        &mut self,
        tab_id: u64,
        path: PathBuf,
        parsed: crate::markdown::MarkdownDoc,
        file_mtime: Option<std::time::SystemTime>,
    ) {
        let Some(idx) = self.tabs.iter().position(|t| t.tab_id == tab_id) else {
            // User closed the placeholder tab while parsing was in flight; discard safely.
            return;
        };

        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
            .to_string();
        let kind_lbl = super::theme::DocKind::from_path(&path).label();
        let loaded_bookmarks = Self::markdown_headings_to_bookmarks(&parsed);
        let selected_bm = if loaded_bookmarks.is_empty() { None } else { Some(0) };
        let restored = self.lookup_last_position(&path);
        let restored_zoom = restored.map(|(_, z)| z.clamp(0.6, 3.0)).unwrap_or(1.0);
        let restored_scroll = restored.map(|(p, _)| p as f32).unwrap_or(0.0);
        let pending_restore = self.tabs[idx].pending_restore.take();
        let (restored_page, restored_view_mode) = match pending_restore {
            Some((pg, vm)) => (pg, vm),
            None => (0, ViewMode::FitWidth),
        };
        let restored_last_page_vm = if restored_view_mode.is_page_view() {
            restored_view_mode
        } else {
            ViewMode::FitWidth
        };

        self.record_recent_file(&path);

        if idx == self.active_tab {
            self.bg_jobs.active_loading_job_id = None;
            self.file_path = path.clone();
            self.view.current_page_index = restored_page;
            self.view.view_mode = restored_view_mode;
            self.view.last_page_view_mode = restored_last_page_vm;
            self.view.zoom_level = restored_zoom;
            self.view.pan_x = 0.0;
            self.view.scroll_y = restored_scroll;
            self.view.scroll_x = 0.0;
            self.history.last_file_mtime = file_mtime;
            self.outline.bookmarks = loaded_bookmarks.clone();
            self.outline.selected_bookmark = selected_bm;
            self.outline.bookmark_scroll_y = 0;
            self.markdown_doc = Some(parsed);
            self.md_source = Some(String::new());
            self.md_editor = None;
            self.md_editor_mode = super::text_editor::MdEditorMode::Preview;
            self.md_doc_gen = self.md_doc_gen.wrapping_add(1);
            self.md_layout = None;
            self.md_active_hits.clear();
            self.epub_finish_saved_key = None;
            self.epub_finish_rating = self
                .markdown_doc
                .as_ref()
                .and_then(|d| d.book_meta.as_ref().map(|m| m.title.trim()))
                .filter(|t| !t.is_empty())
                .and_then(|title| {
                    if self.vault.unlocked {
                        self.vault
                            .data
                            .finished_epubs
                            .iter()
                            .find(|b| b.title.eq_ignore_ascii_case(title))
                            .map(|b| b.rating.clamp(1, 5))
                    } else {
                        None
                    }
                })
                .unwrap_or(5);

            let slot = &mut self.tabs[idx];
            slot.loading_job_id = None;
            slot.file_path = path;
            slot.view.current_page_index = restored_page;
            slot.view.view_mode = restored_view_mode;
            slot.view.last_page_view_mode = restored_last_page_vm;
            slot.view.zoom_level = restored_zoom;
            slot.view.scroll_y = restored_scroll;
            slot.outline.bookmarks = loaded_bookmarks;
            slot.outline.selected_bookmark = selected_bm;
            slot.history.last_file_mtime = file_mtime;
            slot.markdown_doc = None;
            slot.md_source = None;
            slot.md_editor_mode = super::text_editor::MdEditorMode::Preview;

            self.sync_epub_tab_resources();
        } else {
            // Background tab finished while user is working in a different tab:
            // populate only the target slot in place without touching active state or unsaved edits.
            let slot = &mut self.tabs[idx];
            slot.loading_job_id = None;
            slot.file_path = path;
            slot.view.current_page_index = restored_page;
            slot.view.view_mode = restored_view_mode;
            slot.view.last_page_view_mode = restored_last_page_vm;
            slot.view.zoom_level = restored_zoom;
            slot.view.scroll_y = restored_scroll;
            slot.outline.bookmarks = loaded_bookmarks;
            slot.outline.selected_bookmark = selected_bm;
            slot.history.last_file_mtime = file_mtime;
            slot.markdown_doc = Some(parsed);
            slot.md_source = Some(String::new());
            slot.md_editor_mode = super::text_editor::MdEditorMode::Preview;
        }

        self.status_notice = Some(format!("Opened {kind_lbl} '{fname}'"));
        self.update_title_bar();
        self.request_redraw();
    }

    /// Removes the placeholder tab and reports the error when a background EPUB/Word open fails (R1).
    pub(super) fn fail_loading_markdown_tab(&mut self, tab_id: u64, path: PathBuf, error: String) {
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
            .to_string();
        if let Some(idx) = self.tabs.iter().position(|t| t.tab_id == tab_id) {
            self.close_tab(idx);
        }
        self.status_notice = Some(format!("Failed to open '{fname}': {error}"));
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn attach_parsed_markdown_document(
        &mut self,
        path: PathBuf,
        new_tab: bool,
        raw_opt: Option<String>,
        parsed: crate::markdown::MarkdownDoc,
        file_mtime: Option<std::time::SystemTime>,
    ) {
        let is_epub = Self::is_epub_path(&path);
        let is_word = Self::is_word_path(&path);
        let raw = raw_opt.unwrap_or_default();
        let loaded_bookmarks = Self::markdown_headings_to_bookmarks(&parsed);

        if new_tab && !self.tabs.is_empty() {
            self.sync_active_tab_to_slot();
        }
        self.invalidate_page_caches();
        self.grid.thumbnail_cache.clear();
        self.grid.thumbnail_cache.shrink_to_fit();
        self.doc = None;
        self.comic.doc = None;
        self.bg_jobs.active_loading_job_id = None;

        let restored = self.lookup_last_position(&path);
        let restored_zoom = restored.map(|(_, z)| z.clamp(0.6, 3.0)).unwrap_or(1.0);
        let restored_scroll = restored.map(|(p, _)| p as f32).unwrap_or(0.0);

        self.file_path = path.clone();
        self.view.current_page_index = 0;
        self.view.view_mode = ViewMode::FitWidth;
        self.view.last_page_view_mode = ViewMode::FitWidth;
        self.view.zoom_level = restored_zoom;
        self.view.pan_x = 0.0;
        self.view.scroll_y = restored_scroll;
        self.view.scroll_x = 0.0;
        self.view.nav_back_stack.clear();
        self.view.nav_forward_stack.clear();
        self.hovered_link = None;
        self.hovered_form_field = None;
        self.last_measurement = None;
        self.compare_mode = None;
        self.deskew_bar = None;
        self.outline.roman_end = 0;
        self.outline.skip_pages = 0;
        self.history.bw_pages.clear();
        self.history.undo_stack.clear();
        self.history.redo_stack.clear();
        self.history.undo_generation = 0;
        self.history.saved_undo_generation = 0;
        self.history.redacted = false;
        self.history.has_unsaved_edits = false;
        self.history.last_file_mtime = file_mtime;
        self.flatten_confirm_at = None;
        self.input_mode = InputMode::Normal;
        self.drag_start = None;
        self.grid.drag_page = None;
        self.grid.selected_thumbs.clear();
        self.grid.last_thumb_anchor = None;
        self.grid.scroll_y = 0.0;
        self.search.query.clear();
        self.search.matches.clear();
        self.search.current_match = 0;
        self.search.incremental = None;
        self.outline.bookmarks = loaded_bookmarks.clone();
        self.outline.selected_bookmark = if self.outline.bookmarks.is_empty() { None } else { Some(0) };
        self.outline.bookmark_scroll_y = 0;
        let initial_mode = if self.ui_skin.uses_distinct_style() && !is_epub && !is_word {
            super::text_editor::MdEditorMode::Split
        } else {
            super::text_editor::MdEditorMode::Preview
        };
        self.markdown_doc = Some(parsed);
        self.md_source = Some(raw);
        self.md_editor = None;
        self.md_editor_mode = initial_mode;
        self.md_doc_gen = self.md_doc_gen.wrapping_add(1);
        self.md_layout = None;
        self.md_active_hits.clear();
        self.epub_finish_saved_key = None;
        self.epub_finish_rating = self
            .markdown_doc
            .as_ref()
            .and_then(|d| d.book_meta.as_ref().map(|m| m.title.trim()))
            .filter(|t| !t.is_empty())
            .and_then(|title| {
                if self.vault.unlocked {
                    self.vault.data
                        .finished_epubs
                        .iter()
                        .find(|b| b.title.eq_ignore_ascii_case(title))
                        .map(|b| b.rating.clamp(1, 5))
                } else {
                    None
                }
            })
            .unwrap_or(5);

        self.record_recent_file(&path);

        let tab_id = self.alloc_tab_id();
        let slot = DocumentTab {
            tab_id,
            loading_job_id: None,
            pending_restore: None,
            doc: None,
            file_path: path,
            view: TabViewportState {
                view_mode: ViewMode::FitWidth,
                last_page_view_mode: ViewMode::FitWidth,
                scroll_mode: self.view.scroll_mode,
                zoom_level: restored_zoom,
                scroll_y: restored_scroll,
                ..TabViewportState::default()
            },
            grid_scroll_y: 0.0,
            outline: TabBookmarksState {
                roman_end: 0,
                skip_pages: 0,
                bookmarks: loaded_bookmarks,
                selected_bookmark: self.outline.selected_bookmark,
                bookmark_scroll_y: 0,
                ..TabBookmarksState::default()
            },
            history: TabHistoryState {
                undo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                redo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                undo_generation: 0,
                saved_undo_generation: 0,
                next_undo_generation: 0,
                redacted: false,
                has_unsaved_edits: false,
                last_file_mtime: file_mtime,
                bw_pages: HashSet::new(),
                ..TabHistoryState::default()
            },
            markdown_doc: None,
            md_source: None,
            md_editor_mode: initial_mode,
            comic_doc: None,
        };
        if new_tab || self.tabs.is_empty() {
            self.tabs.push(slot);
            self.active_tab = self.tabs.len() - 1;
        } else if self.active_tab < self.tabs.len() {
            self.tabs[self.active_tab] = slot;
        }

        self.sync_epub_tab_resources();
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn reload_active_comic(&mut self) -> bool {
        if !self.is_comic_tab() || self.file_path.as_os_str().is_empty() {
            return false;
        }
        let fallback = self
            .file_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Comic");
        let archive = match crate::comic::ComicArchive::open(&self.file_path) {
            Ok(a) => a,
            Err(e) => {
                self.status_notice = Some(format!("Cannot reload '{fallback}': {e}"));
                self.request_redraw();
                return false;
            }
        };
        let count = archive.page_count();
        self.invalidate_page_caches();
        self.comic.doc = Some(archive);
        if count > 0 {
            let max_idx = count.min(u16::MAX as usize).saturating_sub(1) as u16;
            self.view.current_page_index = self.view.current_page_index.min(max_idx);
        } else {
            self.view.current_page_index = 0;
        }
        let mtime = Self::read_file_mtime(&self.file_path);
        self.history.last_file_mtime = mtime;
        if self.active_tab < self.tabs.len() {
            self.tabs[self.active_tab].history.last_file_mtime = mtime;
            self.tabs[self.active_tab].view.current_page_index = self.view.current_page_index;
        }
        self.status_notice = Some("Reloaded Comic archive".to_string());
        self.update_title_bar();
        self.request_redraw();
        true
    }

    fn load_comic_document(&mut self, path: PathBuf, new_tab: bool) -> Result<()> {
        let archive = crate::comic::ComicArchive::open(&path)?;
        let page_count = archive.page_count();
        let file_mtime = Self::read_file_mtime(&path);

        if new_tab && !self.tabs.is_empty() {
            self.sync_active_tab_to_slot();
        }
        self.invalidate_page_caches();
        self.grid.thumbnail_cache.clear();
        self.grid.thumbnail_cache.shrink_to_fit();
        self.doc = None;
        self.markdown_doc = None;
        self.md_source = None;
        self.md_editor = None;
        self.md_layout = None;
        self.md_active_hits.clear();

        let restored = self.lookup_last_position(&path);
        let (restored_page, restored_zoom) = restored
            .map(|(p, z)| {
                let max_p = page_count.min(u16::MAX as usize).saturating_sub(1) as u16;
                (
                    if page_count > 0 { p.min(max_p) } else { 0 },
                    z.clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL),
                )
            })
            .unwrap_or((0, 1.0));

        // Respect ComicInfo.xml Manga RTL flag automatically when opening a file fresh
        if restored.is_none() {
            if let Some(ref info) = archive.info {
                if info.manga_rtl {
                    self.comic.prefs.rtl_manga = true;
                }
            }
        }

        self.file_path = path.clone();
        self.view.current_page_index = restored_page;
        self.view.view_mode = ViewMode::FitPage;
        self.view.last_page_view_mode = ViewMode::FitPage;
        self.view.zoom_level = restored_zoom;
        self.view.pan_x = 0.0;
        self.view.scroll_y = 0.0;
        self.view.scroll_x = 0.0;
        self.view.nav_back_stack.clear();
        self.view.nav_forward_stack.clear();
        self.hovered_link = None;
        self.hovered_form_field = None;
        self.last_measurement = None;
        self.compare_mode = None;
        self.deskew_bar = None;
        self.outline.roman_end = 0;
        self.outline.skip_pages = 0;
        self.history.bw_pages.clear();
        self.history.undo_stack.clear();
        self.history.redo_stack.clear();
        self.history.undo_generation = 0;
        self.history.saved_undo_generation = 0;
        self.history.redacted = false;
        self.history.has_unsaved_edits = false;
        self.history.last_file_mtime = file_mtime;
        self.flatten_confirm_at = None;
        self.input_mode = InputMode::Normal;
        self.drag_start = None;
        self.grid.drag_page = None;
        self.grid.selected_thumbs.clear();
        self.grid.last_thumb_anchor = None;
        self.grid.scroll_y = 0.0;
        self.search.query.clear();
        self.search.matches.clear();
        self.search.current_match = 0;
        self.search.incremental = None;
        self.outline.bookmarks.clear();
        self.outline.selected_bookmark = None;
        self.outline.bookmark_scroll_y = 0;
        self.comic.scrubber_drag = false;
        self.comic.sidebar_scroll = 0;
        self.comic.doc = Some(archive);
        self.bg_jobs.active_loading_job_id = None;

        self.record_recent_file(&path);

        let tab_id = self.alloc_tab_id();
        let slot = DocumentTab {
            tab_id,
            loading_job_id: None,
            pending_restore: None,
            doc: None,
            file_path: path,
            view: TabViewportState {
                current_page_index: restored_page,
                scroll_mode: self.view.scroll_mode,
                zoom_level: restored_zoom,
                ..TabViewportState::default()
            },
            grid_scroll_y: 0.0,
            outline: TabBookmarksState {
                roman_end: 0,
                skip_pages: 0,
                bookmarks: Vec::new(),
                selected_bookmark: None,
                bookmark_scroll_y: 0,
                ..TabBookmarksState::default()
            },
            history: TabHistoryState {
                undo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                redo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                undo_generation: 0,
                saved_undo_generation: 0,
                next_undo_generation: 0,
                redacted: false,
                has_unsaved_edits: false,
                last_file_mtime: file_mtime,
                bw_pages: HashSet::new(),
                ..TabHistoryState::default()
            },
            markdown_doc: None,
            md_source: None,
            md_editor_mode: super::text_editor::MdEditorMode::Preview,
            comic_doc: None,
        };
        if new_tab || self.tabs.is_empty() {
            self.tabs.push(slot);
            self.active_tab = self.tabs.len() - 1;
        } else if self.active_tab < self.tabs.len() {
            self.tabs[self.active_tab] = slot;
        }

        self.sync_epub_tab_resources();
        self.ensure_active_tab_scrolled_into_view();
        self.update_title_bar();
        self.request_redraw();
        Ok(())
    }

    /// Loads `path` into the current tab using an optional `password` (never stored after loading).
    pub(super) fn load_document_with_password(
        &mut self,
        path: PathBuf,
        password: Option<&str>,
    ) -> Result<OpenOutcome> {
        if Self::is_doc_reader_path(&path) {
            return self.load_markdown_document(path, false);
        }
        if Self::is_comic_path(&path) {
            self.load_comic_document(path, false)?;
            return Ok(OpenOutcome::Opened);
        }
        let loaded = self.engine.load_pdf_with_password(&path, password)?;
        let (skip_pages, roman_end) = PdfEngine::read_page_labels_skip_and_roman_from_doc(&loaded);
        let (loaded_bookmarks, bookmarks_truncated) =
            PdfEngine::load_bookmarks_with_skip_and_truncated(&loaded, &path, skip_pages, roman_end);

        // Strictly drop previous cached page bitmaps, thumbnail cache, and previous document
        self.invalidate_page_caches();
        self.grid.thumbnail_cache.clear();
        self.grid.thumbnail_cache.shrink_to_fit();
        self.doc = None;
        self.markdown_doc = None;
        self.comic.doc = None;
        self.bg_jobs.active_loading_job_id = None;
        self.md_layout = None;
        self.md_active_hits.clear();

        let file_mtime = Self::read_file_mtime(&path);
        let page_count = loaded.pages().len();
        let (restored_page, restored_zoom) = self
            .lookup_last_position(&path)
            .map(|(p, z)| {
                (
                    if page_count > 0 { p.min(page_count - 1) } else { 0 },
                    z.clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL),
                )
            })
            .unwrap_or((0, 1.0));
        self.file_path = path.clone();
        self.view.current_page_index = restored_page;
        self.view.zoom_level = restored_zoom;
        self.view.pan_x = 0.0;
        self.view.scroll_y = 0.0;
        self.view.scroll_x = 0.0;
        self.view.nav_back_stack.clear();
        self.view.nav_forward_stack.clear();
        self.hovered_link = None;
        self.hovered_form_field = None;
        self.last_measurement = None;
        self.compare_mode = None;
        self.deskew_bar = None;
        self.outline.roman_end = roman_end;
        self.outline.skip_pages = skip_pages;
        self.history.bw_pages.clear();
        self.history.undo_stack.clear();
        self.history.redo_stack.clear();
        self.history.undo_generation = 0;
        self.history.saved_undo_generation = 0;
        self.history.redacted = false;
        self.history.metadata_scrubbed = false;
        self.history.pdf_password = password.map(|s| super::state::ZeroizedPassword::new(s.to_string()));
        self.history.has_unsaved_edits = false;
        self.outline.bookmarks_dirty = false;
        self.outline.bookmarks_truncated = bookmarks_truncated;
        self.history.signed_save_warning_shown = false;
        self.history.last_file_mtime = file_mtime;
        self.flatten_confirm_at = None;
        self.input_mode = InputMode::Normal;
        self.drag_start = None;
        self.grid.drag_page = None;
        self.grid.selected_thumbs.clear();
        self.grid.last_thumb_anchor = None;
        self.grid.scroll_y = 0.0;
        self.search.query.clear();
        self.search.matches.clear();
        self.search.current_match = 0;
        self.search.incremental = None;
        self.outline.bookmarks = loaded_bookmarks;
        self.outline.selected_bookmark = if self.outline.bookmarks.is_empty() {
            None
        } else {
            Some(0)
        };
        self.outline.bookmark_scroll_y = 0;
        self.doc = Some(loaded);
        self.sync_epub_tab_resources();

        self.record_recent_file(&path);

        if self.tabs.is_empty() {
            let tab_id = self.alloc_tab_id();
            self.tabs.push(DocumentTab {
                tab_id,
                loading_job_id: None,
                pending_restore: None,
                doc: None,
                file_path: path,
                view: TabViewportState {
                    current_page_index: restored_page,
                    view_mode: self.view.view_mode,
                    last_page_view_mode: self.view.last_page_view_mode,
                    scroll_mode: self.view.scroll_mode,
                    zoom_level: restored_zoom,
                    ..TabViewportState::default()
                },
                outline: TabBookmarksState {
                    roman_end,
                    skip_pages,
                    bookmarks: self.outline.bookmarks.clone(),
                    selected_bookmark: self.outline.selected_bookmark,
                    bookmark_scroll_y: 0,
                ..TabBookmarksState::default()
            },
                grid_scroll_y: 0.0,
                history: TabHistoryState {
                    bw_pages: HashSet::new(),
                    undo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                    redo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                    undo_generation: 0,
                    saved_undo_generation: 0,
                    next_undo_generation: 0,
                    redacted: false,
                    has_unsaved_edits: false,
                    last_file_mtime: file_mtime,
                ..TabHistoryState::default()
            },
                markdown_doc: None,
                md_source: None,
                md_editor_mode: super::text_editor::MdEditorMode::Preview,
                comic_doc: None,
            });
            self.active_tab = 0;
            self.tab_scroll_offset = 0;
        } else if self.active_tab < self.tabs.len() {
            let slot = &mut self.tabs[self.active_tab];
            slot.loading_job_id = None;
            slot.pending_restore = None;
            slot.file_path = path;
            slot.view.current_page_index = restored_page;
            slot.view.zoom_level = restored_zoom;
            slot.view.pan_x = 0.0;
            slot.view.scroll_y = 0.0;
            slot.view.scroll_x = 0.0;
            slot.view.nav_back_stack.clear();
            slot.view.nav_forward_stack.clear();
            slot.outline = TabBookmarksState {
                roman_end,
                skip_pages,
                bookmarks: self.outline.bookmarks.clone(),
                selected_bookmark: self.outline.selected_bookmark,
                bookmark_scroll_y: 0,
                ..TabBookmarksState::default()
            };
            slot.grid_scroll_y = 0.0;
            slot.history = TabHistoryState {
                last_file_mtime: file_mtime,
                ..TabHistoryState::default()
            };
        }

        self.update_title_bar();
        self.request_redraw();
        Ok(OpenOutcome::Opened)
    }

    /// Opens `path` in a brand-new tab and switches to it immediately, freeing the previous tab's bitmaps.
    /// If `path` is encrypted and requires a password, enters `InputMode::PasswordPrompt` (3 attempts).
    pub fn open_document_in_new_tab(&mut self, path: PathBuf) -> Result<()> {
        self.open_document_with_outcome(path, true).map(|_| ())
    }

    pub(super) fn open_document_in_new_tab_with_password(
        &mut self,
        path: PathBuf,
        password: Option<&str>,
    ) -> Result<OpenOutcome> {
        if Self::is_doc_reader_path(&path) {
            return self.load_markdown_document(path, true);
        }
        if Self::is_comic_path(&path) {
            self.load_comic_document(path, true)?;
            return Ok(OpenOutcome::Opened);
        }
        if self.tabs.is_empty() {
            return self.load_document_with_password(path, password);
        }
        let loaded = self.engine.load_pdf_with_password(&path, password)?;
        let (skip_pages, roman_end) = PdfEngine::read_page_labels_skip_and_roman_from_doc(&loaded);
        let (loaded_bookmarks, bookmarks_truncated) =
            PdfEngine::load_bookmarks_with_skip_and_truncated(&loaded, &path, skip_pages, roman_end);
        let selected_bookmark = if loaded_bookmarks.is_empty() {
            None
        } else {
            Some(0)
        };

        self.record_recent_file(&path);

        // Save current active tab into its slot and release all cached bitmaps
        self.sync_active_tab_to_slot();
        self.invalidate_page_caches();
        self.grid.thumbnail_cache.clear();
        self.grid.thumbnail_cache.shrink_to_fit();

        let file_mtime = Self::read_file_mtime(&path);
        let page_count = loaded.pages().len();
        let (restored_page, restored_zoom) = self
            .lookup_last_position(&path)
            .map(|(p, z)| {
                (
                    if page_count > 0 { p.min(page_count - 1) } else { 0 },
                    z.clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL),
                )
            })
            .unwrap_or((0, 1.0));
        let new_idx = self.tabs.len();
        let tab_id = self.alloc_tab_id();
        self.tabs.push(DocumentTab {
            tab_id,
            loading_job_id: None,
            pending_restore: None,
            doc: None,
            file_path: path.clone(),
            view: TabViewportState {
                current_page_index: restored_page,
                scroll_mode: self.view.scroll_mode,
                zoom_level: restored_zoom,
                ..TabViewportState::default()
            },
            outline: TabBookmarksState {
                roman_end,
                skip_pages,
                bookmarks: loaded_bookmarks.clone(),
                selected_bookmark,
                bookmark_scroll_y: 0,
                ..TabBookmarksState::default()
            },
            grid_scroll_y: 0.0,
            history: TabHistoryState {
                bw_pages: HashSet::new(),
                undo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                redo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                undo_generation: 0,
                saved_undo_generation: 0,
                next_undo_generation: 0,
                redacted: false,
                has_unsaved_edits: false,
                last_file_mtime: file_mtime,
                ..TabHistoryState::default()
            },
            markdown_doc: None,
            md_source: None,
            md_editor_mode: super::text_editor::MdEditorMode::Preview,
            comic_doc: None,
        });

        self.active_tab = new_idx;
        self.bg_jobs.active_loading_job_id = None;
        self.doc = Some(loaded);
        self.markdown_doc = None;
        self.comic.doc = None;
        self.md_layout = None;
        self.md_active_hits.clear();
        self.file_path = path;
        self.view.current_page_index = restored_page;
        self.view.view_mode = ViewMode::FitWidth;
        self.view.last_page_view_mode = ViewMode::FitWidth;
        self.view.zoom_level = restored_zoom;
        self.view.pan_x = 0.0;
        self.view.scroll_y = 0.0;
        self.view.scroll_x = 0.0;
        self.view.nav_back_stack.clear();
        self.view.nav_forward_stack.clear();
        self.hovered_link = None;
        self.hovered_form_field = None;
        self.last_measurement = None;
        self.compare_mode = None;
        self.deskew_bar = None;
        self.outline.roman_end = roman_end;
        self.outline.skip_pages = skip_pages;
        self.outline.bookmarks = loaded_bookmarks;
        self.outline.selected_bookmark = selected_bookmark;
        self.outline.bookmark_scroll_y = 0;
        self.outline.bookmarks_dirty = false;
        self.outline.bookmarks_truncated = bookmarks_truncated;
        self.grid.scroll_y = 0.0;
        self.history.bw_pages.clear();
        self.history.undo_stack.clear();
        self.history.redo_stack.clear();
        self.history.undo_generation = 0;
        self.history.saved_undo_generation = 0;
        self.history.redacted = false;
        self.history.metadata_scrubbed = false;
        self.history.pdf_password = password.map(|s| super::state::ZeroizedPassword::new(s.to_string()));
        self.history.has_unsaved_edits = false;
        self.history.signed_save_warning_shown = false;
        self.history.last_file_mtime = file_mtime;
        self.flatten_confirm_at = None;
        self.grid.selected_thumbs.clear();
        self.grid.last_thumb_anchor = None;
        self.search.query.clear();
        self.search.matches.clear();
        self.search.current_match = 0;
        self.search.incremental = None;
        self.input_mode = InputMode::Normal;
        self.drag_start = None;
        self.grid.drag_page = None;
        self.sync_epub_tab_resources();
        self.ensure_active_tab_scrolled_into_view();

        self.update_title_bar();
        self.request_redraw();
        Ok(OpenOutcome::Opened)
    }

    /// Opens an in-memory PDF byte vector in a brand-new tab named `virtual_path` (used by Combine Multiple PDFs & Create PDF from Images).
    pub fn open_bytes_in_new_tab(&mut self, bytes: Vec<u8>, virtual_path: PathBuf) -> Result<()> {
        self.open_bytes_in_new_tab_with_password(bytes, virtual_path, None)
    }

    /// Opens an in-memory (optionally password-protected) PDF byte vector in a brand-new tab.
    pub fn open_bytes_in_new_tab_with_password(
        &mut self,
        bytes: Vec<u8>,
        virtual_path: PathBuf,
        password: Option<&str>,
    ) -> Result<()> {
        let loaded = self
            .engine
            .load_pdf_from_bytes_safe_with_password(bytes, password)?;
        self.sync_active_tab_to_slot();
        self.invalidate_page_caches();
        self.grid.thumbnail_cache.clear();
        self.grid.thumbnail_cache.shrink_to_fit();

        let new_idx = self.tabs.len();
        let tab_id = self.alloc_tab_id();
        self.tabs.push(DocumentTab {
            tab_id,
            loading_job_id: None,
            pending_restore: None,
            doc: None,
            file_path: virtual_path.clone(),
            view: TabViewportState {
                scroll_mode: self.view.scroll_mode,
                ..TabViewportState::default()
            },
            grid_scroll_y: 0.0,
            outline: TabBookmarksState {
                roman_end: 0,
                skip_pages: 0,
                bookmarks: Vec::new(),
                selected_bookmark: None,
                bookmark_scroll_y: 0,
                ..TabBookmarksState::default()
            },
            history: TabHistoryState {
                undo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                redo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                undo_generation: 1,
                saved_undo_generation: 0,
                next_undo_generation: 1,
                redacted: false,
                pdf_password: password.map(|p| super::state::ZeroizedPassword::new(p.to_string())),
                has_unsaved_edits: true,
                last_file_mtime: None,
                bw_pages: HashSet::new(),
                ..TabHistoryState::default()
            },
            markdown_doc: None,
            md_source: None,
            md_editor_mode: super::text_editor::MdEditorMode::Preview,
            comic_doc: None,
        });

        self.active_tab = new_idx;
        self.bg_jobs.active_loading_job_id = None;
        self.doc = Some(loaded);
        self.markdown_doc = None;
        self.comic.doc = None;
        self.md_layout = None;
        self.md_active_hits.clear();
        self.file_path = virtual_path;
        self.view.current_page_index = 0;
        self.view.view_mode = ViewMode::FitWidth;
        self.view.last_page_view_mode = ViewMode::FitWidth;
        self.view.zoom_level = 1.0;
        self.view.pan_x = 0.0;
        self.view.scroll_y = 0.0;
        self.view.scroll_x = 0.0;
        self.view.nav_back_stack.clear();
        self.view.nav_forward_stack.clear();
        self.hovered_link = None;
        self.hovered_form_field = None;
        self.last_measurement = None;
        self.compare_mode = None;
        self.deskew_bar = None;
        self.outline.roman_end = 0;
        self.outline.skip_pages = 0;
        self.outline.bookmarks.clear();
        self.outline.selected_bookmark = None;
        self.outline.bookmark_scroll_y = 0;
        self.grid.scroll_y = 0.0;
        self.history.bw_pages.clear();
        self.history.undo_stack.clear();
        self.history.redo_stack.clear();
        self.history.undo_generation = 1;
        self.history.saved_undo_generation = 0;
        self.history.pdf_password =
            password.map(|p| super::state::ZeroizedPassword::new(p.to_string()));
        self.history.redacted = false;
        self.history.has_unsaved_edits = true;
        self.history.last_file_mtime = None;
        self.flatten_confirm_at = None;
        self.grid.selected_thumbs.clear();
        self.grid.last_thumb_anchor = None;
        self.search.query.clear();
        self.search.matches.clear();
        self.search.current_match = 0;
        self.search.incremental = None;
        self.input_mode = InputMode::Normal;
        self.drag_start = None;
        self.grid.drag_page = None;
        self.sync_epub_tab_resources();
        self.ensure_active_tab_scrolled_into_view();

        self.update_title_bar();
        self.request_redraw();
        Ok(())
    }

    /// Opens recovered unsaved Markdown or LaTeX source in a new editable Split tab
    /// marked with `has_unsaved_edits = true` so the user can review and press `Ctrl+S`.
    pub(super) fn open_recovered_markdown_tab(
        &mut self,
        target_path: PathBuf,
        src: String,
        parsed: crate::markdown::MarkdownDoc,
    ) -> bool {
        self.sync_active_tab_to_slot();
        self.invalidate_page_caches();
        self.grid.thumbnail_cache.clear();
        self.grid.thumbnail_cache.shrink_to_fit();

        let new_idx = self.tabs.len();
        let tab_id = self.alloc_tab_id();
        let loaded_bookmarks = Self::markdown_headings_to_bookmarks(&parsed);
        let selected_bm = if loaded_bookmarks.is_empty() { None } else { Some(0) };
        let editor = super::text_editor::TextEditorState::from_text(&src);

        self.tabs.push(DocumentTab {
            tab_id,
            loading_job_id: None,
            pending_restore: None,
            doc: None,
            file_path: target_path.clone(),
            view: TabViewportState {
                scroll_mode: self.view.scroll_mode,
                ..TabViewportState::default()
            },
            grid_scroll_y: 0.0,
            outline: TabBookmarksState {
                roman_end: 0,
                skip_pages: 0,
                bookmarks: loaded_bookmarks.clone(),
                selected_bookmark: selected_bm,
                bookmark_scroll_y: 0,
                ..TabBookmarksState::default()
            },
            history: TabHistoryState {
                undo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                redo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                undo_generation: 1,
                saved_undo_generation: 0,
                next_undo_generation: 1,
                redacted: false,
                has_unsaved_edits: true,
                last_file_mtime: None,
                bw_pages: HashSet::new(),
                ..TabHistoryState::default()
            },
            markdown_doc: Some(parsed.clone()),
            md_source: Some(src.clone()),
            md_editor_mode: super::text_editor::MdEditorMode::Split,
            comic_doc: None,
        });

        self.showing_today_tab = false;
        self.showing_quran_tab = false;
        self.showing_landing_tab = false;
        self.active_tab = new_idx;
        self.bg_jobs.active_loading_job_id = None;
        self.doc = None;
        self.comic.doc = None;
        self.markdown_doc = Some(parsed);
        self.md_source = Some(src);
        self.md_editor = Some(editor);
        self.md_editor_mode = super::text_editor::MdEditorMode::Split;
        self.md_layout = None;
        self.md_active_hits.clear();
        self.file_path = target_path;
        self.outline.bookmarks = loaded_bookmarks;
        self.outline.selected_bookmark = selected_bm;
        self.history.undo_generation = 1;
        self.history.saved_undo_generation = 0;
        self.history.has_unsaved_edits = true;
        self.history.last_file_mtime = None;
        self.ensure_active_tab_scrolled_into_view();
        self.update_title_bar();
        self.request_redraw();
        true
    }

    pub(super) fn switch_to_tab(&mut self, target_idx: usize) {
        let was_special = self.showing_today_tab || self.showing_quran_tab || self.showing_landing_tab;
        self.showing_today_tab = false;
        self.showing_quran_tab = false;
        self.showing_landing_tab = false;
        self.drop_quran_if_unused();
        if target_idx >= self.tabs.len() || (target_idx == self.active_tab && !was_special) {
            self.show_tab_list_popover = false;
            self.tab_context_menu = None;
            return;
        }
        if target_idx == self.active_tab && was_special {
            self.show_tab_list_popover = false;
            self.tab_context_menu = None;
            self.update_title_bar();
            self.request_redraw();
            return;
        }
        self.sync_active_tab_to_slot();
        // Zero-RAM discipline for inactive tabs: immediately free cached page and thumbnail bitmaps
        self.invalidate_page_caches();
        self.grid.thumbnail_cache.clear();
        self.grid.thumbnail_cache.shrink_to_fit();
        self.compare_mode = None;
        self.drag_start = None;
        self.dragging_annotation = None;
        self.ink_stroke_screen_pts.clear();
        self.hand_pan_drag_last = None;
        self.scrollbar_drag = false;
        self.hscrollbar_drag = false;
        self.grid.drag_page = None;
        self.grid.hovered_thumb = None;
        self.grid.selected_thumbs.clear();
        self.grid.last_thumb_anchor = None;
        self.grid.context_menu = None;
        self.annot_context_menu = None;
        self.deskew_bar = None;
        self.open_menu = None;
        self.show_reading_mode_popover = false;
        self.show_scroll_mode_popover = false;
        self.active_row2_popover = None;
        self.release_left_sidebar_panel_caches();
        self.left_thumbs_scroll = 0.0;
        self.left_search_scroll = 0;
        self.close_inspector_panel();
        self.show_notifications = false;
        self.show_tab_list_popover = false;
        self.tab_context_menu = None;
        self.input_mode = InputMode::Normal;

        self.load_slot_into_active(target_idx);
        // Materialize lazy deferred PDF tab on first visit
        if self.doc.is_none()
            && self.markdown_doc.is_none()
            && self.comic.doc.is_none()
            && self.bg_jobs.active_loading_job_id.is_none()
            && target_idx < self.tabs.len()
        {
            if let Some((saved_page, saved_vm)) = self.tabs[target_idx].pending_restore.take() {
                let path = self.file_path.clone();
                if let Ok(OpenOutcome::Opened) = self.load_document_with_password(path, None) {
                    let total = self.total_pages();
                    if total > 0 {
                        self.view.current_page_index = saved_page.min(total - 1);
                    }
                    self.view.view_mode = saved_vm;
                    self.view.last_page_view_mode = if saved_vm.is_page_view() {
                        saved_vm
                    } else {
                        ViewMode::FitWidth
                    };
                    if self.active_tab < self.tabs.len() {
                        self.tabs[self.active_tab].view.current_page_index =
                            self.view.current_page_index;
                        self.tabs[self.active_tab].view.view_mode = self.view.view_mode;
                        self.tabs[self.active_tab].view.last_page_view_mode =
                            self.view.last_page_view_mode;
                    }
                }
            }
        }
        self.ensure_active_tab_scrolled_into_view();
        let fname = self.filename_display();
        self.status_notice = Some(format!(
            "Switched to tab {}: '{}'",
            target_idx + 1,
            fname
        ));
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn cycle_next_tab(&mut self) {
        if self.tabs.len() <= 1 {
            return;
        }
        let next = (self.active_tab + 1) % self.tabs.len();
        self.switch_to_tab(next);
    }

    /// Resets active document fields back to the clean Welcome Screen state (0 MB document RAM).
    fn reset_to_welcome_screen(&mut self, notice: String) {
        self.doc = None;
        self.bg_jobs.active_loading_job_id = None;
        self.tabs.clear();
        self.active_tab = 0;
        self.tab_scroll_offset = 0;
        self.show_tab_list_popover = false;
        self.tab_list_scroll = 0;
        self.tab_context_menu = None;
        self.grid.context_menu = None;
        self.annot_context_menu = None;
        self.compare_mode = None;
        self.deskew_bar = None;
        self.close_inspector_panel();
        self.hovered_form_field = None;
        self.last_measurement = None;
        self.file_path = PathBuf::new();
        self.view.current_page_index = 0;
        self.view.view_mode = ViewMode::FitWidth;
        self.view.last_page_view_mode = ViewMode::FitWidth;
        self.view.zoom_level = 1.0;
        self.view.pan_x = 0.0;
        self.view.scroll_y = 0.0;
        self.view.scroll_x = 0.0;
        self.view.nav_back_stack.clear();
        self.view.nav_forward_stack.clear();
        self.hovered_link = None;
        self.outline.roman_end = 0;
        self.outline.skip_pages = 0;
        self.outline.bookmarks.clear();
        self.outline.selected_bookmark = None;
        self.outline.bookmark_scroll_y = 0;
        self.grid.scroll_y = 0.0;
        self.history.bw_pages.clear();
        self.history.undo_stack.clear();
        self.history.redo_stack.clear();
        self.history.undo_generation = 0;
        self.history.saved_undo_generation = 0;
        self.history.redacted = false;
        self.history.has_unsaved_edits = false;
        self.history.last_file_mtime = None;
        self.flatten_confirm_at = None;
        self.grid.selected_thumbs.clear();
        self.grid.last_thumb_anchor = None;
        self.search.query.clear();
        self.search.matches.clear();
        self.search.current_match = 0;
        self.search.incremental = None;
        self.input_mode = InputMode::Normal;
        self.drag_start = None;
        self.grid.drag_page = None;
        self.cached_text_view = None;
        self.active_note_popover = None;
        self.dragging_annotation = None;
        self.markdown_doc = None;
        self.comic.doc = None;
        self.md_source = None;
        self.md_editor = None;
        self.md_layout = None;
        self.md_active_hits.clear();
        self.invalidate_page_caches();
        self.sync_epub_tab_resources();
        self.status_notice = Some(notice);
        self.update_title_bar();
        self.request_redraw();
    }

    /// Closes the tab at `close_idx`. Returns `true` if the last remaining tab was closed
    /// (which cleanly returns MicroPDF to the Welcome Screen).
    pub(super) fn close_tab(&mut self, close_idx: usize) -> bool {
        if close_idx >= self.tabs.len() {
            return false;
        }
        self.sync_active_tab_to_slot();
        let closed_tab_id = self.tabs[close_idx].tab_id;
        let closed_path = self.tabs[close_idx].file_path.clone();
        let sess_dir = crate::recovery::session_dir(&self.recovery_dir, &self.recovery_session_id);
        crate::recovery::clear_recovery_snapshot(&sess_dir, &format!("tab_{closed_tab_id}"));
        let closed_page = self.tabs[close_idx].view.current_page_index;
        let closed_scroll = self.tabs[close_idx].view.scroll_y;
        let closed_zoom = self.tabs[close_idx].view.zoom_level;
        if !closed_path.as_os_str().is_empty() {
            let closed_is_md = super::theme::DocKind::from_path(&closed_path).is_reflowable();
            let pos = if closed_is_md {
                closed_scroll.round().clamp(0.0, 65535.0) as u16
            } else {
                closed_page
            };
            self.record_last_position(&closed_path, pos, closed_zoom);
        }
        self.invalidate_page_caches();
        self.grid.thumbnail_cache.clear();
        self.grid.thumbnail_cache.shrink_to_fit();
        self.tab_context_menu = None;
        self.grid.context_menu = None;
        self.close_inspector_panel();

        let closed_name = self.tabs[close_idx]
            .file_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("tab")
            .to_string();
        let closed_is_active = close_idx == self.active_tab;
        self.tabs.remove(close_idx);

        if self.tabs.is_empty() {
            self.reset_to_welcome_screen(format!("Closed '{closed_name}' — Welcome Screen"));
            return true;
        }
        if closed_is_active {
            self.close_editor_popout(false);
        }

        let mut next_active = if close_idx < self.active_tab {
            self.active_tab - 1
        } else {
            self.active_tab.min(self.tabs.len() - 1)
        };
        if let Some(kind) = self.tab_format_filter {
            if self.tab_doc_kind(next_active) != kind {
                if let Some(sib) = (0..self.tabs.len()).find(|&i| self.tab_doc_kind(i) == kind) {
                    next_active = sib;
                } else {
                    self.tab_format_filter = None;
                }
            }
        }
        self.load_slot_into_active(next_active);
        self.ensure_active_tab_scrolled_into_view();
        self.status_notice = Some(format!("Closed tab '{closed_name}'"));
        self.update_title_bar();
        self.request_redraw();
        false
    }

    /// Closes every open tab EXCEPT `keep_idx`, freeing all closed PDFs immediately.
    pub(super) fn close_other_tabs(&mut self, keep_idx: usize) {
        if self.tabs.len() <= 1 || keep_idx >= self.tabs.len() {
            self.tab_context_menu = None;
            self.show_tab_list_popover = false;
            return;
        }
        if keep_idx != self.active_tab {
            self.switch_to_tab(keep_idx);
        }
        let sess_dir = crate::recovery::session_dir(&self.recovery_dir, &self.recovery_session_id);
        let closed_count = self.tabs.len() - 1;
        let active_slot = self.tabs.remove(self.active_tab);
        for t in &self.tabs {
            crate::recovery::clear_recovery_snapshot(&sess_dir, &format!("tab_{}", t.tab_id));
        }
        self.tabs.clear();
        self.tabs.push(active_slot);
        self.active_tab = 0;
        self.tab_scroll_offset = 0;
        self.show_tab_list_popover = false;
        self.tab_context_menu = None;
        let kept = self.filename_display();
        self.status_notice = Some(format!(
            "Closed {closed_count} other tab(s) — kept '{kept}'"
        ));
        self.update_title_bar();
        self.request_redraw();
    }

    /// Closes all tabs to the right of `anchor_idx`.
    pub(super) fn close_tabs_to_right(&mut self, anchor_idx: usize) {
        if anchor_idx + 1 >= self.tabs.len() {
            self.tab_context_menu = None;
            return;
        }
        let closed_count = self.tabs.len() - (anchor_idx + 1);
        if self.active_tab > anchor_idx {
            self.switch_to_tab(anchor_idx);
        }
        let sess_dir = crate::recovery::session_dir(&self.recovery_dir, &self.recovery_session_id);
        for t in &self.tabs[(anchor_idx + 1)..] {
            crate::recovery::clear_recovery_snapshot(&sess_dir, &format!("tab_{}", t.tab_id));
        }
        self.tabs.truncate(anchor_idx + 1);
        self.tab_context_menu = None;
        self.ensure_active_tab_scrolled_into_view();
        self.status_notice = Some(format!("Closed {closed_count} tab(s) to the right"));
        self.update_title_bar();
        self.request_redraw();
    }

    /// Closes all open tabs and returns cleanly to the Welcome Screen.
    pub(super) fn close_all_tabs(&mut self) {
        if self.tabs.is_empty() && !self.has_any_document() {
            self.tab_context_menu = None;
            self.show_tab_list_popover = false;
            return;
        }
        let count = self.tabs.len().max(1);
        crate::recovery::clear_session_recovery_snapshots(
            &self.recovery_dir,
            &self.recovery_session_id,
        );
        self.invalidate_page_caches();
        self.grid.thumbnail_cache.clear();
        self.grid.thumbnail_cache.shrink_to_fit();
        self.reset_to_welcome_screen(format!("Closed all {count} tab(s) — Welcome Screen"));
    }

    /// Computes horizontal tab strip geometry (supports Option A: Scrollable Tab Strip + `▾` All-Tabs button).
    /// Returns `(overflowing, visible_start, visible_end_excl, tab_w, strip_x, left_arr_x, right_arr_x, plus_x, list_x, btn_w, list_w)`.
    pub(super) fn tab_strip_layout(
        &self,
        buf_w: u32,
        scale_factor: f64,
    ) -> (bool, usize, usize, u32, i32, i32, i32, i32, i32, u32, u32) {
        let s = scale_factor as f32;
        let vis_count_total = if self.tabs.is_empty() {
            0
        } else {
            self.visible_tab_indices().len()
        };
        let num_tabs = vis_count_total.max(1);
        let tab_gap = (3.0 * s).round() as i32;
        let pinned_w = if self.vault.unlocked { (82.0 * s).round() as i32 + tab_gap } else { 0 };
        let pad_l = (8.0 * s).round() as i32 + pinned_w;
        let pad_r = (8.0 * s).round() as i32;
        let plus_w = (26.0 * s).round() as u32;
        let list_lbl = if self.tabs.len() > 1 {
            format!("{} ▾", self.tabs.len())
        } else {
            "▾".to_string()
        };
        let font_sz = (11.0 * s).clamp(9.5, 22.0);
        let list_w = (super::ui_draw::measure_text(&list_lbl, font_sz, true).ceil() as u32
            + (14.0 * s).round() as u32)
            .max((26.0 * s).round() as u32);
        let arr_w = (22.0 * s).round() as u32;
        let min_tab_w = (128.0 * s).round() as u32;
        let max_tab_w = (210.0 * s).round() as u32;

        let right_controls_w = plus_w + list_w + (8.0 * s).round() as u32;
        let base_avail = buf_w
            .saturating_sub((pad_l + pad_r) as u32 + right_controls_w)
            .max(min_tab_w);

        let needed_at_min = (num_tabs as u32) * min_tab_w + (num_tabs.saturating_sub(1) as u32) * (tab_gap as u32);
        let overflowing = vis_count_total > 1 && needed_at_min > base_avail;

        let (strip_x, strip_avail, left_arr_x, right_arr_x) = if overflowing {
            let sx = pad_l + arr_w as i32 + 3;
            let sa = base_avail.saturating_sub(arr_w * 2 + 8).max(min_tab_w);
            let rx = sx + sa as i32 + 3;
            (sx, sa, pad_l, rx)
        } else {
            (pad_l, base_avail, -100, -100)
        };

        let (tab_w, visible_count) = if overflowing {
            let vc = ((strip_avail + tab_gap as u32) / (min_tab_w + tab_gap as u32)).max(1) as usize;
            let tw = ((strip_avail.saturating_sub((vc.saturating_sub(1) as u32) * (tab_gap as u32)))
                / (vc as u32))
                .clamp(min_tab_w, max_tab_w);
            (tw, vc.min(num_tabs))
        } else {
            let tw = ((strip_avail.saturating_sub((num_tabs.saturating_sub(1) as u32) * (tab_gap as u32)))
                / (num_tabs as u32))
                .clamp(min_tab_w, max_tab_w);
            (tw, num_tabs)
        };

        let max_offset = num_tabs.saturating_sub(visible_count);
        let visible_start = if overflowing {
            self.tab_scroll_offset.min(max_offset)
        } else {
            0
        };
        let visible_end = (visible_start + visible_count).min(num_tabs);

        let list_x = buf_w as i32 - pad_r - list_w as i32;
        let plus_x = if overflowing {
            list_x - plus_w as i32 - 4
        } else {
            let end_of_tabs = strip_x + ((visible_end - visible_start) as i32) * (tab_w as i32 + tab_gap);
            (end_of_tabs + 2).min(list_x - plus_w as i32 - 4)
        };

        (
            overflowing,
            visible_start,
            visible_end,
            tab_w,
            strip_x,
            left_arr_x,
            right_arr_x,
            plus_x,
            list_x,
            plus_w,
            list_w,
        )
    }

    pub(super) fn ensure_active_tab_scrolled_into_view(&mut self) {
        if let Some(kind) = self.tab_format_filter {
            if !self.tabs.is_empty()
                && self.active_tab < self.tabs.len()
                && self.tab_doc_kind(self.active_tab) != kind
            {
                self.tab_format_filter = None;
            }
        }
        let (buf_w, sf) = if let Some(w) = self.window.as_ref() {
            (w.inner_size().width.max(320), self.effective_scale_factor(w.scale_factor()))
        } else {
            (1024, 1.0)
        };
        let (overflowing, vis_start, vis_end, _, _, _, _, _, _, _, _) = self.tab_strip_layout(buf_w, sf);
        if !overflowing {
            self.tab_scroll_offset = 0;
            return;
        }
        let vis_tabs = self.visible_tab_indices();
        let active_vis = vis_tabs.iter().position(|&i| i == self.active_tab).unwrap_or(0);
        let vis_count = vis_end.saturating_sub(vis_start).max(1);
        if active_vis < self.tab_scroll_offset {
            self.tab_scroll_offset = active_vis;
        } else if active_vis >= self.tab_scroll_offset + vis_count {
            self.tab_scroll_offset = active_vis + 1 - vis_count;
        }
    }

    pub(super) fn scroll_tab_strip(&mut self, delta: isize) {
        let (buf_w, sf) = if let Some(w) = self.window.as_ref() {
            (w.inner_size().width.max(320), self.effective_scale_factor(w.scale_factor()))
        } else {
            (1024, 1.0)
        };
        let (overflowing, vis_start, vis_end, _, _, _, _, _, _, _, _) = self.tab_strip_layout(buf_w, sf);
        if !overflowing {
            self.tab_scroll_offset = 0;
            return;
        }
        let vis_count = vis_end.saturating_sub(vis_start).max(1);
        let total_vis = self.visible_tab_indices().len();
        let max_off = total_vis.saturating_sub(vis_count);
        let next = (self.tab_scroll_offset as isize + delta).clamp(0, max_off as isize) as usize;
        if next != self.tab_scroll_offset {
            self.tab_scroll_offset = next;
            self.request_redraw();
        }
    }

    #[inline(never)]
    pub(super) fn draw_tab_bar(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        menu_bar_h: u32,
        tab_bar_h: u32,
        scale_factor: f64,
    ) {
        if tab_bar_h == 0 {
            return;
        }
        let theme = self.ui_theme();
        let s = scale_factor as f32;
        let top_y = menu_bar_h as i32;
        let font_sz = (11.5 * s).clamp(10.0, 24.0);
        let badge_sz = (10.5 * s).clamp(9.0, 20.0);

        fill_rect_clipped(buffer, buf_w, buf_h, 0, top_y, buf_w, tab_bar_h, theme.tabbar_bg);
        fill_rect_clipped(
            buffer,
            buf_w,
            buf_h,
            0,
            top_y + tab_bar_h.saturating_sub(1) as i32,
            buf_w,
            1,
            theme.divider,
        );

        let (
            overflowing,
            vis_start,
            vis_end,
            tab_w,
            strip_x,
            left_arr_x,
            right_arr_x,
            plus_x,
            list_x,
            plus_btn_w,
            list_btn_w,
        ) = self.tab_strip_layout(buf_w, scale_factor);

        let tab_gap = (3.0 * s).round() as i32;
        let tab_y = top_y + (3.0 * s).round() as i32;
        let tab_h = tab_bar_h.saturating_sub((3.0 * s).round() as u32);
        let rad = (6.0 * s).clamp(4.0, 10.0);
        let close_sz = (16.0 * s).round() as u32;
        let close_ic = (10.0 * s).round() as u32;
        let btn_h = (22.0 * s).round() as u32;
        let btn_y = top_y + ((tab_bar_h.saturating_sub(btn_h)) / 2) as i32;
        let arr_w = (22.0 * s).round() as u32;
        let arr_ic = (11.0 * s).round() as u32;

        let vis_tabs = self.visible_tab_indices();
        if self.vault.unlocked {
            let pin_x = (8.0 * s).round() as i32;
            let pin_w = (82.0 * s).round() as u32;
            let pin_active = self.showing_today_tab;
            let pin_hov = self.hovered_widget == Some(UiHit::TodayTab);
            if pin_active {
                super::ui_draw::fill_top_rounded_rect(buffer, buf_w, buf_h, pin_x, tab_y, pin_w, tab_h, rad, theme.tab_active_bg);
                super::ui_draw::stroke_rounded_rect(buffer, buf_w, buf_h, pin_x, tab_y, pin_w, tab_h.saturating_sub(1), rad, theme.tab_active_border);
                fill_rect_clipped(buffer, buf_w, buf_h, pin_x + 1, tab_y + tab_h as i32 - 2, pin_w.saturating_sub(2), 2, theme.tab_active_bg);
                super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, pin_x + 6, tab_y, pin_w.saturating_sub(12), 2, 1.0, theme.accent);
            } else if pin_hov {
                super::ui_draw::fill_top_rounded_rect(buffer, buf_w, buf_h, pin_x, tab_y + 1, pin_w, tab_h.saturating_sub(2), rad, theme.tab_hover_bg);
            }
            let pin_lbl = "Today";
            let text_col = if pin_active { theme.text_primary } else { theme.text_secondary };
            let dot_r = (3.5 * s).clamp(2.5, 4.5);
            super::ui_draw::fill_circle_aa(buffer, buf_w, buf_h, pin_x as f32 + 12.0, tab_y as f32 + (tab_h as f32) * 0.5, dot_r, theme.accent);
            super::ui_draw::draw_text_vcenter(buffer, buf_w, buf_h, pin_x + 21, tab_y, tab_h, pin_x + pin_w as i32 - 6, pin_lbl, font_sz, text_col, pin_active);
        }
        // Scroll arrows `<` and `>` only when tabs overflow the window width
        if overflowing {
            let can_left = vis_start > 0;
            let can_right = vis_end < vis_tabs.len();
            let l_hov = can_left && self.hovered_widget == Some(UiHit::TabScrollLeft);
            if l_hov {
                super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, left_arr_x, btn_y, arr_w, btn_h, (4.0 * s).max(3.0), theme.hover_bg);
            }
            super::ui_draw::draw_icon(
                buffer, buf_w, buf_h, super::ui_draw::UiIcon::ChevronLeft,
                left_arr_x + ((arr_w.saturating_sub(arr_ic)) / 2) as i32,
                btn_y + ((btn_h.saturating_sub(arr_ic)) / 2) as i32,
                arr_ic,
                if can_left { theme.text_primary } else { theme.text_muted },
            );

            let r_hov = can_right && self.hovered_widget == Some(UiHit::TabScrollRight);
            if r_hov {
                super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, right_arr_x, btn_y, arr_w, btn_h, (4.0 * s).max(3.0), theme.hover_bg);
            }
            super::ui_draw::draw_icon(
                buffer, buf_w, buf_h, super::ui_draw::UiIcon::ChevronRight,
                right_arr_x + ((arr_w.saturating_sub(arr_ic)) / 2) as i32,
                btn_y + ((btn_h.saturating_sub(arr_ic)) / 2) as i32,
                arr_ic,
                if can_right { theme.text_primary } else { theme.text_muted },
            );
        }

        let mut cur_x = strip_x;
        for vis_pos in vis_start..vis_end {
            let idx = if vis_tabs.is_empty() { 0 } else { vis_tabs[vis_pos] };
            let is_active = !self.showing_today_tab && !self.showing_quran_tab && !self.showing_landing_tab && idx == self.active_tab;
            let is_tab_hov = matches!(
                self.hovered_widget,
                Some(UiHit::Tab(i)) | Some(UiHit::TabFavorite(i)) | Some(UiHit::TabClose(i)) if i == idx
            );
            let is_fav_hov = self.hovered_widget == Some(UiHit::TabFavorite(idx));
            let is_close_hov = self.hovered_widget == Some(UiHit::TabClose(idx));

            if is_active {
                super::ui_draw::fill_top_rounded_rect(
                    buffer, buf_w, buf_h, cur_x, tab_y, tab_w, tab_h, rad, theme.tab_active_bg,
                );
                super::ui_draw::stroke_rounded_rect(
                    buffer, buf_w, buf_h, cur_x, tab_y, tab_w, tab_h.saturating_sub(1), rad, theme.tab_active_border,
                );
                fill_rect_clipped(
                    buffer, buf_w, buf_h,
                    cur_x + 1, tab_y + tab_h as i32 - 2, tab_w.saturating_sub(2), 2,
                    theme.tab_active_bg,
                );
                super::ui_draw::fill_rounded_rect(
                    buffer, buf_w, buf_h,
                    cur_x + (6.0 * s).round() as i32, tab_y,
                    tab_w.saturating_sub((12.0 * s).round() as u32),
                    (2.0 * s).round().max(2.0) as u32,
                    1.0, theme.accent,
                );
            } else if is_tab_hov {
                super::ui_draw::fill_top_rounded_rect(
                    buffer, buf_w, buf_h, cur_x, tab_y + 1, tab_w, tab_h.saturating_sub(2), rad, theme.tab_hover_bg,
                );
            }

            let is_dirty = if is_active {
                self.history.has_unsaved_edits
            } else {
                self.tabs.get(idx).map(|t| t.history.has_unsaved_edits).unwrap_or(false)
            };

            let tab_path = if is_active {
                &self.file_path
            } else if let Some(slot) = self.tabs.get(idx) {
                &slot.file_path
            } else {
                &self.file_path
            };
            let is_starred = !tab_path.as_os_str().is_empty() && self.favorites.is_starred(tab_path);

            let is_loading = if is_active {
                self.bg_jobs.active_loading_job_id.is_some()
            } else {
                self.tabs
                    .get(idx)
                    .map(|t| t.loading_job_id.is_some())
                    .unwrap_or(false)
            };
            let base_fname = if is_active {
                self.filename_display()
            } else if let Some(slot) = self.tabs.get(idx) {
                slot.file_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("document.pdf")
                    .to_string()
            } else {
                "No PDF Open".to_string()
            };
            let fname = if is_loading {
                format!("Loading {base_fname}...")
            } else {
                base_fname
            };

            let is_dark = self.ui_theme_mode == super::theme::UiThemeMode::Dark;
            let doc_kind = self.tab_doc_kind(idx);
            let doc_ic_sz = (13.5 * s).round().clamp(11.0, 24.0) as u32;
            let mut text_x = cur_x + (8.0 * s).round() as i32;
            if is_dirty {
                let dot_r = (3.0 * s).clamp(2.5, 5.0);
                super::ui_draw::fill_circle_aa(
                    buffer, buf_w, buf_h,
                    text_x as f32 + dot_r, tab_y as f32 + (tab_h as f32) * 0.5,
                    dot_r, theme.accent,
                );
                text_x += (dot_r * 2.0 + 5.0 * s).round() as i32;
            }

            let show_close = !self.tabs.is_empty();
            let close_x = cur_x + tab_w as i32 - close_sz as i32 - (6.0 * s).round() as i32;
            let close_y = tab_y + ((tab_h.saturating_sub(close_sz)) / 2) as i32;
            let star_sz = close_sz;
            let star_ic = (11.0 * s).round() as u32;
            let star_x = close_x - star_sz as i32 - (2.0 * s).round() as i32;
            let star_y = close_y;

            let label_right = if show_close { star_x - 3 } else { cur_x + tab_w as i32 - 6 };
            if text_x + doc_ic_sz as i32 + (4.0 * s).round() as i32 <= label_right {
                let doc_ic_y = tab_y + ((tab_h.saturating_sub(doc_ic_sz)) / 2) as i32;
                super::ui_draw::draw_doc_type_icon(
                    buffer, buf_w, buf_h, doc_kind, text_x, doc_ic_y, doc_ic_sz, is_dark,
                );
                text_x += doc_ic_sz as i32 + (5.0 * s).round() as i32;
            }

            let label_budget = (label_right - text_x - (2.0 * s).round() as i32).max(12) as f32;
            let label = super::ui_draw::truncate_ellipsis(&fname, label_budget, font_sz, is_active);
            let text_col = if is_active { theme.text_primary } else { theme.text_secondary };
            super::ui_draw::draw_text_vcenter(
                buffer, buf_w, buf_h, text_x, tab_y, tab_h, label_right, &label, font_sz, text_col, is_active,
            );

            if show_close {
                if is_fav_hov {
                    super::ui_draw::fill_rounded_rect(
                        buffer, buf_w, buf_h, star_x, star_y, star_sz, star_sz, (star_sz as f32) * 0.5, theme.hover_bg,
                    );
                }
                let star_col = if is_starred {
                    0x00F5_9E0B
                } else if is_fav_hov {
                    theme.accent
                } else {
                    theme.text_muted
                };
                super::ui_draw::draw_icon(
                    buffer, buf_w, buf_h, super::ui_draw::UiIcon::Star,
                    star_x + ((star_sz.saturating_sub(star_ic)) / 2) as i32,
                    star_y + ((star_sz.saturating_sub(star_ic)) / 2) as i32,
                    star_ic,
                    star_col,
                );

                if is_close_hov {
                    super::ui_draw::fill_rounded_rect(
                        buffer, buf_w, buf_h, close_x, close_y, close_sz, close_sz, (close_sz as f32) * 0.5, theme.danger_soft_bg,
                    );
                }
                super::ui_draw::draw_icon(
                    buffer, buf_w, buf_h, super::ui_draw::UiIcon::Close,
                    close_x + ((close_sz.saturating_sub(close_ic)) / 2) as i32,
                    close_y + ((close_sz.saturating_sub(close_ic)) / 2) as i32,
                    close_ic,
                    if is_close_hov { theme.danger } else { theme.text_muted },
                );
            }

            cur_x += tab_w as i32 + tab_gap;
        }

        // `+` New Tab button
        let plus_hov = self.hovered_widget == Some(UiHit::TabNew);
        if plus_hov {
            super::ui_draw::fill_rounded_rect(
                buffer, buf_w, buf_h, plus_x, btn_y, plus_btn_w, btn_h, (5.0 * s).max(3.0), theme.hover_bg,
            );
        }
        let ic = (12.0 * s).round() as u32;
        super::ui_draw::draw_icon(
            buffer, buf_w, buf_h, super::ui_draw::UiIcon::Plus,
            plus_x + ((plus_btn_w.saturating_sub(ic)) / 2) as i32,
            btn_y + ((btn_h.saturating_sub(ic)) / 2) as i32,
            ic,
            if plus_hov { theme.accent } else { theme.text_secondary },
        );

        // `▾` All-Tabs overflow list button (always reachable on the right; displays count when >1)
        let list_hov = self.hovered_widget == Some(UiHit::TabListToggle) || self.show_tab_list_popover;
        let list_bg = if self.show_tab_list_popover {
            theme.accent_soft_bg
        } else if list_hov {
            theme.hover_bg
        } else if overflowing {
            theme.surface_elevated
        } else {
            theme.tabbar_bg
        };
        if list_hov || overflowing {
            super::ui_draw::fill_rounded_rect(
                buffer, buf_w, buf_h, list_x, btn_y, list_btn_w, btn_h, (5.0 * s).max(3.0), list_bg,
            );
            super::ui_draw::stroke_rounded_rect(
                buffer, buf_w, buf_h, list_x, btn_y, list_btn_w, btn_h, (5.0 * s).max(3.0),
                if self.show_tab_list_popover { theme.accent } else { theme.border_subtle },
            );
        }
        let list_lbl = if self.tabs.len() > 1 {
            format!("{} ▾", self.tabs.len())
        } else {
            "▾".to_string()
        };
        let lw = super::ui_draw::measure_text(&list_lbl, badge_sz, true);
        let lfg = if self.show_tab_list_popover {
            theme.accent_soft_fg
        } else if overflowing || list_hov {
            theme.text_primary
        } else {
            theme.text_secondary
        };
        super::ui_draw::draw_text_vcenter(
            buffer, buf_w, buf_h,
            list_x + ((list_btn_w as f32 - lw) * 0.5).round() as i32,
            btn_y, btn_h, list_x + list_btn_w as i32,
            &list_lbl, badge_sz, lfg, true,
        );
    }

    pub(super) fn hit_test_tab_bar(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        menu_bar_h: u32,
        tab_bar_h: u32,
        scale_factor: f64,
    ) -> Option<TabBarHit> {
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if iy < menu_bar_h as i32 || iy >= (menu_bar_h + tab_bar_h) as i32 {
            return None;
        }
        let s = scale_factor as f32;
        if self.vault.unlocked {
            let pin_x = (8.0 * s).round() as i32;
            let pin_w = (82.0 * s).round() as i32;
            if ix >= pin_x && ix < pin_x + pin_w {
                return Some(TabBarHit::TodayTab);
            }
        }
        let (
            overflowing,
            vis_start,
            vis_end,
            tab_w,
            strip_x,
            left_arr_x,
            right_arr_x,
            plus_x,
            list_x,
            plus_btn_w,
            list_btn_w,
        ) = self.tab_strip_layout(buf_w, scale_factor);

        let arr_w = (22.0 * s).round() as i32;
        if overflowing {
            if ix >= left_arr_x && ix < left_arr_x + arr_w {
                return Some(TabBarHit::ScrollLeft);
            }
            if ix >= right_arr_x && ix < right_arr_x + arr_w {
                return Some(TabBarHit::ScrollRight);
            }
        }
        if ix >= list_x && ix <= list_x + list_btn_w as i32 {
            return Some(TabBarHit::TabListToggle);
        }
        if ix >= plus_x && ix <= plus_x + plus_btn_w as i32 {
            return Some(TabBarHit::NewTab);
        }

        let vis_tabs = self.visible_tab_indices();
        let tab_gap = (3.0 * s).round() as i32;
        let close_sz = (16.0 * s).round() as i32;
        let mut cur_x = strip_x;
        for vis_pos in vis_start..vis_end {
            let idx = if vis_tabs.is_empty() { 0 } else { vis_tabs[vis_pos] };
            if ix >= cur_x && ix < cur_x + tab_w as i32 {
                let close_x = cur_x + tab_w as i32 - close_sz - (6.0 * s).round() as i32;
                let star_x = close_x - close_sz - (2.0 * s).round() as i32;
                if !self.tabs.is_empty() && ix >= close_x {
                    return Some(TabBarHit::CloseTab(idx));
                } else if !self.tabs.is_empty() && ix >= star_x {
                    return Some(TabBarHit::FavoriteTab(idx));
                } else {
                    return Some(TabBarHit::SwitchTab(idx));
                }
            }
            cur_x += tab_w as i32 + tab_gap;
        }
        None
    }

    // -------------------------------------------------------------------------
    // All-Tabs Overflow Dropdown Popover (`▾`)
    // -------------------------------------------------------------------------

    fn tab_list_popover_geometry(
        &self,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        sf: f64,
    ) -> (i32, i32, u32, u32, u32, u32, u32, usize) {
        let s = sf as f32;
        let pw = ((290.0 * s).round() as u32).min(buf_w.saturating_sub(24));
        let hdr_h = (28.0 * s).round() as u32;
        let row_h = (28.0 * s).round() as u32;
        let foot_h = (34.0 * s).round() as u32;
        let max_rows = (((buf_h.saturating_sub(top_bars_h + hdr_h + foot_h + 60)) / row_h.max(1)) as usize)
            .clamp(4, 14);
        let vis_rows = self.tabs.len().max(1).min(max_rows);
        let ph = hdr_h + (vis_rows as u32) * row_h + foot_h + (8.0 * s).round() as u32;
        let px = (buf_w as i32 - pw as i32 - (8.0 * s).round() as i32).max(8);
        let py = top_bars_h as i32 + (4.0 * s).round() as i32;
        (px, py, pw, ph, hdr_h, row_h, foot_h, vis_rows)
    }

    #[inline(never)]
    pub(super) fn draw_tab_list_popover(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        sf: f64,
    ) {
        if !self.show_tab_list_popover {
            return;
        }
        let theme = self.ui_theme();
        let s = sf as f32;
        let (px, py, pw, ph, hdr_h, row_h, foot_h, vis_rows) =
            self.tab_list_popover_geometry(buf_w, buf_h, top_bars_h, sf);
        let rad = (8.0 * s).clamp(6.0, 12.0);
        let lbl_sz = (11.0 * s).clamp(9.5, 20.0);
        let body_sz = (11.5 * s).clamp(10.0, 22.0);
        let close_sz = (18.0 * s).round() as u32;
        let close_ic = (10.0 * s).round() as u32;

        super::ui_draw::draw_soft_shadow(
            buffer, buf_w, buf_h, px, py, pw, ph, rad,
            (12.0 * s).round() as i32, (4.0 * s).round() as i32,
            theme.shadow_rgb, theme.shadow_max_alpha,
        );
        super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, rad, theme.surface_bg);
        super::ui_draw::stroke_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, rad, theme.border_subtle);

        let hdr_txt = format!("Open Tabs ({})", self.tabs.len());
        super::ui_draw::draw_text_vcenter(
            buffer, buf_w, buf_h, px + (12.0 * s).round() as i32, py, hdr_h,
            px + pw as i32 - 10, &hdr_txt, lbl_sz, theme.text_muted, true,
        );
        fill_rect_clipped(buffer, buf_w, buf_h, px + 1, py + hdr_h as i32, pw.saturating_sub(2), 1, theme.divider);

        let list_top = py + hdr_h as i32 + (4.0 * s).round() as i32;
        if self.tabs.is_empty() {
            super::ui_draw::draw_text_vcenter(
                buffer, buf_w, buf_h, px + (12.0 * s).round() as i32, list_top, row_h,
                px + pw as i32 - 12, "No open documents", body_sz, theme.text_muted, false,
            );
        } else {
            let max_scroll = self.tabs.len().saturating_sub(vis_rows);
            let start = self.tab_list_scroll.min(max_scroll);
            for slot_i in 0..vis_rows {
                let idx = start + slot_i;
                if idx >= self.tabs.len() {
                    break;
                }
                let ry = list_top + (slot_i as i32) * (row_h as i32);
                let is_active = idx == self.active_tab;
                let is_hov = matches!(
                    self.hovered_widget,
                    Some(UiHit::TabList(TabListHit::SwitchTab(i)))
                        | Some(UiHit::TabList(TabListHit::CloseTab(i))) if i == idx
                );
                let is_close_hov = self.hovered_widget == Some(UiHit::TabList(TabListHit::CloseTab(idx)));
                if is_active {
                    super::ui_draw::fill_rounded_rect(
                        buffer, buf_w, buf_h, px + 6, ry + 1, pw.saturating_sub(12), row_h.saturating_sub(2),
                        (5.0 * s).max(3.0), theme.accent_soft_bg,
                    );
                } else if is_hov {
                    super::ui_draw::fill_rounded_rect(
                        buffer, buf_w, buf_h, px + 6, ry + 1, pw.saturating_sub(12), row_h.saturating_sub(2),
                        (5.0 * s).max(3.0), theme.hover_bg,
                    );
                }
                let fname = if is_active {
                    self.filename_display()
                } else {
                    self.tabs[idx]
                        .file_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("document.pdf")
                        .to_string()
                };
                let is_dirty = if is_active {
                    self.history.has_unsaved_edits
                } else {
                    self.tabs[idx].history.has_unsaved_edits
                };
                let is_dark = self.ui_theme_mode == super::theme::UiThemeMode::Dark;
                let doc_kind = self.tab_doc_kind(idx);
                let doc_ic_sz = (14.0 * s).round().clamp(11.0, 24.0) as u32;
                let prefix = if is_active { "✓ " } else { "" };
                let dirty = if is_dirty { "• " } else { "" };
                let full_lbl = format!("{prefix}{dirty}{}. {fname}", idx + 1);
                let cx = px + pw as i32 - close_sz as i32 - (10.0 * s).round() as i32;
                let cy = ry + ((row_h.saturating_sub(close_sz)) / 2) as i32;
                let mut tx = px + (10.0 * s).round() as i32;
                let doc_ic_y = ry + ((row_h.saturating_sub(doc_ic_sz)) / 2) as i32;
                super::ui_draw::draw_doc_type_icon(
                    buffer, buf_w, buf_h, doc_kind, tx, doc_ic_y, doc_ic_sz, is_dark,
                );
                tx += doc_ic_sz as i32 + (6.0 * s).round() as i32;
                let clipped = super::ui_draw::truncate_ellipsis(&full_lbl, (cx - tx - 6).max(20) as f32, body_sz, is_active);
                let fg = if is_active { theme.accent_soft_fg } else { theme.text_primary };
                super::ui_draw::draw_text_vcenter(
                    buffer, buf_w, buf_h, tx, ry, row_h, cx - 4, &clipped, body_sz, fg, is_active,
                );
                if is_close_hov {
                    super::ui_draw::fill_rounded_rect(
                        buffer, buf_w, buf_h, cx, cy, close_sz, close_sz, (close_sz as f32) * 0.5, theme.danger_soft_bg,
                    );
                }
                super::ui_draw::draw_icon(
                    buffer, buf_w, buf_h, super::ui_draw::UiIcon::Close,
                    cx + ((close_sz.saturating_sub(close_ic)) / 2) as i32,
                    cy + ((close_sz.saturating_sub(close_ic)) / 2) as i32,
                    close_ic,
                    if is_close_hov { theme.danger } else { theme.text_muted },
                );
            }
        }

        // Footer actions: Close Other Tabs | Close All Tabs
        let foot_y = py + ph as i32 - foot_h as i32;
        fill_rect_clipped(buffer, buf_w, buf_h, px + 1, foot_y, pw.saturating_sub(2), 1, theme.divider);
        let pad = (8.0 * s).round() as i32;
        let gap = (6.0 * s).round() as i32;
        let btn_w = (pw.saturating_sub((pad * 2 + gap) as u32)) / 2;
        let bh = (24.0 * s).round() as u32;
        let by = foot_y + ((foot_h.saturating_sub(bh)) / 2) as i32;
        let b_rad = (5.0 * s).max(3.0);

        let o_hov = self.hovered_widget == Some(UiHit::TabList(TabListHit::CloseOthers));
        super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, px + pad, by, btn_w, bh, b_rad, if o_hov { theme.hover_bg } else { theme.surface_elevated });
        super::ui_draw::stroke_rounded_rect(buffer, buf_w, buf_h, px + pad, by, btn_w, bh, b_rad, theme.border_subtle);
        let o_txt = "Close Others";
        let ow = super::ui_draw::measure_text(o_txt, lbl_sz, false);
        super::ui_draw::draw_text_vcenter(
            buffer, buf_w, buf_h, px + pad + ((btn_w as f32 - ow) * 0.5).round() as i32,
            by, bh, px + pad + btn_w as i32 - 2, o_txt, lbl_sz,
            if self.tabs.len() > 1 { theme.text_primary } else { theme.text_muted }, false,
        );

        let ax = px + pad + btn_w as i32 + gap;
        let a_hov = self.hovered_widget == Some(UiHit::TabList(TabListHit::CloseAll));
        super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, ax, by, btn_w, bh, b_rad, if a_hov { theme.danger_soft_bg } else { theme.surface_elevated });
        super::ui_draw::stroke_rounded_rect(buffer, buf_w, buf_h, ax, by, btn_w, bh, b_rad, if a_hov { theme.danger } else { theme.border_subtle });
        let a_txt = "Close All";
        let aw = super::ui_draw::measure_text(a_txt, lbl_sz, true);
        super::ui_draw::draw_text_vcenter(
            buffer, buf_w, buf_h, ax + ((btn_w as f32 - aw) * 0.5).round() as i32,
            by, bh, ax + btn_w as i32 - 2, a_txt, lbl_sz,
            if !self.tabs.is_empty() { theme.danger } else { theme.text_muted }, true,
        );
    }

    pub(super) fn hit_test_tab_list_popover(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        sf: f64,
    ) -> Option<TabListHit> {
        if !self.show_tab_list_popover {
            return None;
        }
        let s = sf as f32;
        let (px, py, pw, ph, hdr_h, row_h, foot_h, vis_rows) =
            self.tab_list_popover_geometry(buf_w, buf_h, top_bars_h, sf);
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if ix < px || ix >= px + pw as i32 || iy < py || iy >= py + ph as i32 {
            return None;
        }
        let foot_y = py + ph as i32 - foot_h as i32;
        if iy >= foot_y {
            let mid = px + (pw as i32) / 2;
            if ix < mid {
                return Some(TabListHit::CloseOthers);
            } else {
                return Some(TabListHit::CloseAll);
            }
        }
        let list_top = py + hdr_h as i32 + (4.0 * s).round() as i32;
        if iy >= list_top && !self.tabs.is_empty() {
            let slot_i = ((iy - list_top) / (row_h as i32)) as usize;
            let max_scroll = self.tabs.len().saturating_sub(vis_rows);
            let idx = self.tab_list_scroll.min(max_scroll) + slot_i;
            if slot_i < vis_rows && idx < self.tabs.len() {
                let close_x = px + pw as i32 - (28.0 * s).round() as i32;
                if ix >= close_x {
                    return Some(TabListHit::CloseTab(idx));
                } else {
                    return Some(TabListHit::SwitchTab(idx));
                }
            }
        }
        Some(TabListHit::InsidePopover)
    }

    // -------------------------------------------------------------------------
    // Right-Click Tab Context Menu (Close Tab / Close Others / Close Right / Close All)
    // -------------------------------------------------------------------------

    fn tab_context_menu_geometry(
        &self,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> Option<(usize, i32, i32, u32, u32, u32)> {
        let (tab_idx, rx, ry) = self.tab_context_menu?;
        let s = sf as f32;
        let mw = (188.0 * s).round() as u32;
        let row_h = (28.0 * s).round() as u32;
        let mh = row_h * 4 + (10.0 * s).round() as u32;
        let x = rx.clamp(6, (buf_w as i32 - mw as i32 - 6).max(6));
        let y = ry.clamp(6, (buf_h as i32 - mh as i32 - 6).max(6));
        Some((tab_idx, x, y, mw, mh, row_h))
    }

    #[inline(never)]
    pub(super) fn draw_tab_context_menu(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) {
        let Some((tab_idx, mx, my, mw, mh, row_h)) = self.tab_context_menu_geometry(buf_w, buf_h, sf) else {
            return;
        };
        let theme = self.ui_theme();
        let s = sf as f32;
        let rad = (7.0 * s).clamp(5.0, 10.0);
        let body_sz = (11.5 * s).clamp(10.0, 20.0);

        super::ui_draw::draw_soft_shadow(
            buffer, buf_w, buf_h, mx, my, mw, mh, rad,
            (10.0 * s).round() as i32, (3.0 * s).round() as i32,
            theme.shadow_rgb, theme.shadow_max_alpha,
        );
        super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.surface_bg);
        super::ui_draw::stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.border_subtle);

        let items: [(TabContextHit, &str, bool, bool); 4] = [
            (TabContextHit::CloseThis, "Close Tab", true, false),
            (TabContextHit::CloseOthers, "Close Other Tabs", self.tabs.len() > 1, false),
            (TabContextHit::CloseRight, "Close Tabs to Right", tab_idx + 1 < self.tabs.len(), false),
            (TabContextHit::CloseAll, "Close All Tabs", !self.tabs.is_empty(), true),
        ];

        let top_pad = (5.0 * s).round() as i32;
        for (i, &(hit, label, enabled, danger)) in items.iter().enumerate() {
            let ry = my + top_pad + (i as i32) * (row_h as i32);
            let hov = enabled && self.hovered_widget == Some(UiHit::TabContext(hit));
            if hov {
                let bg = if danger { theme.danger_soft_bg } else { theme.hover_bg };
                super::ui_draw::fill_rounded_rect(
                    buffer, buf_w, buf_h, mx + 5, ry + 1, mw.saturating_sub(10), row_h.saturating_sub(2),
                    (4.0 * s).max(3.0), bg,
                );
            }
            let fg = if !enabled {
                theme.text_muted
            } else if danger {
                theme.danger
            } else {
                theme.text_primary
            };
            super::ui_draw::draw_text_vcenter(
                buffer, buf_w, buf_h, mx + (12.0 * s).round() as i32, ry, row_h,
                mx + mw as i32 - 8, label, body_sz, fg, danger && enabled,
            );
        }
    }

    pub(super) fn hit_test_tab_context_menu(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> Option<TabContextHit> {
        let (_, x, y, mw, mh, row_h) = self.tab_context_menu_geometry(buf_w, buf_h, sf)?;
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if ix < x || ix >= x + mw as i32 || iy < y || iy >= y + mh as i32 {
            return None;
        }
        let s = sf as f32;
        let top_pad = (5.0 * s).round() as i32;
        let idx = ((iy - (y + top_pad)) / (row_h as i32)).clamp(0, 3) as usize;
        Some(match idx {
            0 => TabContextHit::CloseThis,
            1 => TabContextHit::CloseOthers,
            2 => TabContextHit::CloseRight,
            _ => TabContextHit::CloseAll,
        })
    }

    pub(super) fn execute_tab_context_action(&mut self, hit: TabContextHit) {
        let Some((tab_idx, _, _)) = self.tab_context_menu.take() else {
            return;
        };
        match hit {
            TabContextHit::CloseThis => {
                let _ = self.request_close_action(super::doc_props_modal::PendingCloseAction::CloseTab(tab_idx));
            }
            TabContextHit::CloseOthers => {
                let _ = self.request_close_action(super::doc_props_modal::PendingCloseAction::CloseOtherTabs(tab_idx));
            }
            TabContextHit::CloseRight => {
                let _ = self.request_close_action(super::doc_props_modal::PendingCloseAction::CloseTabsToRight(tab_idx));
            }
            TabContextHit::CloseAll => {
                let _ = self.request_close_action(super::doc_props_modal::PendingCloseAction::CloseAllTabs);
            }
        }
    }

    // -------------------------------------------------------------------------
    // Leftmost Format Drawer Rail (`All` + open format drawers)
    // -------------------------------------------------------------------------

    fn format_drawer_item_rect(
        rail_w: u32,
        top_bars_h: u32,
        content_bot: u32,
        slot: usize,
        sf: f64,
    ) -> Option<(i32, i32, u32, u32)> {
        if rail_w == 0 || content_bot <= top_bars_h {
            return None;
        }
        let s = sf as f32;
        let btn_sz = (28.0 * s)
            .round()
            .min((rail_w.saturating_sub(6)) as f32)
            .max(18.0) as u32;
        let bx = ((rail_w.saturating_sub(btn_sz)) / 2) as i32;
        let pad_top = (8.0 * s).round() as i32;
        let gap = (6.0 * s).round() as i32;
        let by = top_bars_h as i32 + pad_top + (slot as i32) * (btn_sz as i32 + gap);
        if by + (btn_sz as i32) > content_bot as i32 {
            return None;
        }
        Some((bx, by, btn_sz, btn_sz))
    }

    pub(super) fn format_drawer_rect_for(
        &self,
        target: Option<DocKind>,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> Option<(i32, i32, u32, u32)> {
        let rail_w = self.format_rail_width_px(sf);
        let content_bot = buf_h.saturating_sub(status_bar_h);
        let items = self.format_rail_items();
        let slot = items.iter().position(|&(k, _)| k == target)?;
        Self::format_drawer_item_rect(rail_w, top_bars_h, content_bot, slot, sf)
    }

    pub(super) fn format_drawer_tooltip(&self, filter: Option<DocKind>) -> String {
        let items = self.format_rail_items();
        let count = items
            .iter()
            .find(|&&(k, _)| k == filter)
            .map(|&(_, c)| c)
            .unwrap_or(0);
        match filter {
            None => format!("All Open Files ({count})"),
            Some(DocKind::Pdf) => format!("PDF Documents ({count})"),
            Some(DocKind::Word) => format!("Word Documents (.docx) ({count})"),
            Some(DocKind::Comic) => format!("Comic Archives (.cbz) ({count})"),
            Some(DocKind::Epub) => format!("EPUB Books ({count})"),
            Some(DocKind::Markdown) => format!("Markdown Notes ({count})"),
            Some(DocKind::LaTeX) => format!("LaTeX Documents ({count})"),
        }
    }

    #[inline(never)]
    pub(super) fn draw_format_drawer_rail(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        content_bot: u32,
        sf: f64,
    ) {
        let rail_w = self.format_rail_width_px(sf);
        if rail_w == 0 || content_bot <= top_bars_h {
            return;
        }
        let theme = self.ui_theme();
        let s = sf as f32;
        let top_y = top_bars_h as i32;
        let rail_h = content_bot.saturating_sub(top_bars_h);

        fill_rect_clipped(
            buffer,
            buf_w,
            buf_h,
            0,
            top_y,
            rail_w.saturating_sub(1),
            rail_h,
            theme.sidebar_header_bg,
        );
        fill_rect_clipped(
            buffer,
            buf_w,
            buf_h,
            rail_w.saturating_sub(1) as i32,
            top_y,
            1,
            rail_h,
            theme.divider,
        );

        let items = self.format_rail_items();
        let is_dark = self.ui_theme_mode == super::theme::UiThemeMode::Dark;
        let rad = (6.0 * s).clamp(4.0, 9.0);
        let ic_sz = (17.0 * s).round().clamp(12.0, 26.0) as u32;

        for (slot, &(opt_kind, _count)) in items.iter().enumerate() {
            let Some((bx, by, bw, bh)) =
                Self::format_drawer_item_rect(rail_w, top_bars_h, content_bot, slot, sf)
            else {
                break;
            };
            let is_active = self.tab_format_filter == opt_kind;
            let is_hov = self.hovered_widget == Some(UiHit::FormatDrawer(opt_kind));
            let bg = if is_active {
                theme.accent_soft_bg
            } else if is_hov {
                theme.hover_bg
            } else {
                theme.surface_elevated
            };
            let border = if is_active {
                theme.accent
            } else {
                theme.border_subtle
            };
            super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, rad, bg);
            super::ui_draw::stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, rad, border);

            if is_active {
                let bar_w = (3.0 * s).round().max(2.0) as u32;
                let bar_pad = (5.0 * s).round() as i32;
                super::ui_draw::fill_rounded_rect(
                    buffer,
                    buf_w,
                    buf_h,
                    1,
                    by + bar_pad,
                    bar_w,
                    bh.saturating_sub((bar_pad * 2) as u32).max(6),
                    1.5,
                    theme.accent,
                );
            }

            let ix = bx + ((bw.saturating_sub(ic_sz)) / 2) as i32;
            let iy = by + ((bh.saturating_sub(ic_sz)) / 2) as i32;
            match opt_kind {
                None => {
                    let gap_px = (2.0 * s).round().max(1.0) as i32;
                    let cell = ((ic_sz as i32 - gap_px) / 2).max(4) as u32;
                    let cr = (1.5 * s).max(1.0);
                    let col = if is_active {
                        theme.accent
                    } else if is_hov {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    };
                    for gx in 0..2 {
                        for gy in 0..2 {
                            super::ui_draw::fill_rounded_rect(
                                buffer,
                                buf_w,
                                buf_h,
                                ix + gx * (cell as i32 + gap_px),
                                iy + gy * (cell as i32 + gap_px),
                                cell,
                                cell,
                                cr,
                                col,
                            );
                        }
                    }
                }
                Some(kind) => {
                    super::ui_draw::draw_doc_type_icon(
                        buffer, buf_w, buf_h, kind, ix, iy, ic_sz, is_dark,
                    );
                }
            }
        }
    }

    pub(super) fn hit_test_format_drawer_rail(
        &self,
        mx: f64,
        my: f64,
        content_bot: u32,
        top_bars_h: u32,
        sf: f64,
    ) -> Option<Option<DocKind>> {
        let rail_w = self.format_rail_width_px(sf);
        if rail_w == 0 || content_bot <= top_bars_h {
            return None;
        }
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if ix < 0 || ix >= rail_w as i32 || iy < top_bars_h as i32 || iy >= content_bot as i32 {
            return None;
        }
        let items = self.format_rail_items();
        for (slot, &(opt_kind, _)) in items.iter().enumerate() {
            if let Some((bx, by, bw, bh)) =
                Self::format_drawer_item_rect(rail_w, top_bars_h, content_bot, slot, sf)
            {
                if ix >= bx && ix < bx + bw as i32 && iy >= by && iy < by + bh as i32 {
                    return Some(opt_kind);
                }
            }
        }
        None
    }

    pub(super) fn set_tab_format_filter(&mut self, filter: Option<DocKind>) {
        self.tab_format_filter = filter;
        self.tab_scroll_offset = 0;
        if let Some(kind) = filter {
            if self.active_tab >= self.tabs.len() || self.tab_doc_kind(self.active_tab) != kind {
                if let Some(first_match) = (0..self.tabs.len()).find(|&i| self.tab_doc_kind(i) == kind) {
                    self.switch_to_tab(first_match);
                } else {
                    self.tab_format_filter = None;
                }
            }
        }
        self.ensure_active_tab_scrolled_into_view();
        self.request_redraw();
    }
}
