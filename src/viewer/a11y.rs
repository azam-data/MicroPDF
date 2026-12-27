//! Cross-platform screen-reader accessibility tree via AccessKit (`accesskit_winit`).
//!
//! Zero idle RAM overhead: no accessibility tree is allocated or updated unless an OS
//! assistive technology (NVDA / JAWS / Narrator on Windows, VoiceOver on macOS, Orca /
//! AT-SPI on Linux) activates accessibility via `InitialTreeRequested`.

use accesskit::{
    Action, ActionData, ActionRequest, Live, Node, NodeId, Rect, Role, TreeId, TreeInfo, TreeUpdate,
};

use super::state::{InputMode, MenuCategory, PdfViewerApp};

/// Custom winit user event multiplexing background-thread wakes and AccessKit events.
#[derive(Debug)]
pub enum AppUserEvent {
    /// Background worker or single-instance IPC wake.
    Wake,
    /// AccessKit activation, action request, or deactivation event.
    AccessKit(accesskit_winit::Event),
}

impl From<accesskit_winit::Event> for AppUserEvent {
    fn from(ev: accesskit_winit::Event) -> Self {
        Self::AccessKit(ev)
    }
}

pub(super) const NODE_ROOT: NodeId = NodeId(0);
pub(super) const NODE_MENUBAR: NodeId = NodeId(1);
pub(super) const NODE_TABLIST: NodeId = NodeId(2);
pub(super) const NODE_TOOLBAR: NodeId = NodeId(3);
pub(super) const NODE_DOCUMENT: NodeId = NodeId(4);
pub(super) const NODE_STATUSBAR: NodeId = NodeId(5);
pub(super) const NODE_MODAL: NodeId = NodeId(6);
pub(super) const NODE_MODAL_INPUT: NodeId = NodeId(7);
pub(super) const NODE_MODAL_CANCEL: NodeId = NodeId(8);

pub(super) const NODE_BTN_PREV_PAGE: NodeId = NodeId(10);
pub(super) const NODE_BTN_NEXT_PAGE: NodeId = NodeId(11);
pub(super) const NODE_BTN_ZOOM_OUT: NodeId = NodeId(12);
pub(super) const NODE_BTN_ZOOM_IN: NodeId = NodeId(13);
pub(super) const NODE_BTN_SEARCH: NodeId = NodeId(14);
pub(super) const NODE_BTN_PALETTE: NodeId = NodeId(15);

pub(super) const NODE_MENU_BASE: u64 = 100;
pub(super) const NODE_TAB_TODAY: NodeId = NodeId(200);
pub(super) const NODE_TAB_BASE: u64 = 201;
pub(super) const NODE_TEXT_BASE: u64 = 1000;

/// Maximum number of non-empty text lines exposed per active page/view so even huge
/// documents build their accessibility tree in < 1 ms with bounded RAM.
const MAX_ACCESSIBLE_TEXT_LINES: usize = 160;
const MAX_ACCESSIBLE_TEXT_BYTES: usize = 16 * 1024;

/// Builds a complete semantic AccessKit [`TreeUpdate`] reflecting the current viewer state.
///
/// Pure read-only function so both live screen readers and headless unit tests share the
/// exact same tree builder.
pub(super) fn build_accessibility_tree(app: &PdfViewerApp<'_>) -> TreeUpdate {
    let (win_w, win_h) = app
        .window
        .as_ref()
        .map(|w| {
            let sz = w.inner_size();
            (sz.width.max(1) as f64, sz.height.max(1) as f64)
        })
        .unwrap_or((1280.0, 800.0));

    let mut nodes: Vec<(NodeId, Node)> = Vec::with_capacity(64);
    let mut root_children: Vec<NodeId> = Vec::with_capacity(6);

    // 1. Top Menu Bar
    let mut menu_children = Vec::with_capacity(MenuCategory::ALL.len());
    let menu_item_w = 72.0;
    for (idx, cat) in MenuCategory::ALL.iter().enumerate() {
        let id = NodeId(NODE_MENU_BASE + idx as u64);
        let mut item = Node::new(Role::MenuItem);
        item.set_label(cat.label());
        item.add_action(Action::Click);
        item.add_action(Action::Focus);
        item.set_bounds(Rect::new(
            idx as f64 * menu_item_w,
            0.0,
            (idx as f64 + 1.0) * menu_item_w,
            28.0,
        ));
        nodes.push((id, item));
        menu_children.push(id);
    }
    let mut menubar = Node::new(Role::MenuBar);
    menubar.set_label("Main Menu");
    menubar.set_bounds(Rect::new(0.0, 0.0, win_w, 28.0));
    menubar.set_children(menu_children);
    nodes.push((NODE_MENUBAR, menubar));
    root_children.push(NODE_MENUBAR);

    // 2. Tab Strip (Today + open document tabs)
    let mut tab_children = Vec::with_capacity(app.tabs.len() + 1);
    let mut today_tab = Node::new(Role::Tab);
    today_tab.set_label("Today");
    today_tab.set_selected(app.showing_today_tab);
    today_tab.add_action(Action::Click);
    today_tab.add_action(Action::Focus);
    today_tab.set_bounds(Rect::new(0.0, 28.0, 96.0, 58.0));
    nodes.push((NODE_TAB_TODAY, today_tab));
    tab_children.push(NODE_TAB_TODAY);

    for (idx, tab) in app.tabs.iter().enumerate() {
        let id = NodeId(NODE_TAB_BASE + idx as u64);
        let mut tnode = Node::new(Role::Tab);
        let tab_label = if idx == app.active_tab {
            let dirty = if app.history.has_unsaved_edits { "* " } else { "" };
            format!("{dirty}{}", app.filename_display())
        } else {
            let dirty = if tab.history.has_unsaved_edits { "* " } else { "" };
            let name = tab
                .file_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Tab {}", idx + 1));
            format!("{dirty}{name}")
        };
        tnode.set_label(tab_label);
        let is_selected = !app.showing_today_tab
            && !app.showing_quran_tab
            && !app.showing_landing_tab
            && idx == app.active_tab;
        tnode.set_selected(is_selected);
        tnode.add_action(Action::Click);
        tnode.add_action(Action::Focus);
        let x0 = 96.0 + idx as f64 * 140.0;
        tnode.set_bounds(Rect::new(x0, 28.0, x0 + 140.0, 58.0));
        nodes.push((id, tnode));
        tab_children.push(id);
    }
    let mut tablist = Node::new(Role::TabList);
    tablist.set_label("Open Tabs");
    tablist.set_bounds(Rect::new(0.0, 28.0, win_w, 58.0));
    tablist.set_children(tab_children);
    nodes.push((NODE_TABLIST, tablist));
    root_children.push(NODE_TABLIST);

    // 3. Action Toolbar
    let toolbar_defs: [(NodeId, &str); 6] = [
        (NODE_BTN_PREV_PAGE, "Previous Page"),
        (NODE_BTN_NEXT_PAGE, "Next Page"),
        (NODE_BTN_ZOOM_OUT, "Zoom Out"),
        (NODE_BTN_ZOOM_IN, "Zoom In"),
        (NODE_BTN_SEARCH, "Find in Document (Ctrl+F)"),
        (NODE_BTN_PALETTE, "Command Palette (Ctrl+K)"),
    ];
    let mut tb_children = Vec::with_capacity(toolbar_defs.len());
    for (i, (id, label)) in toolbar_defs.iter().enumerate() {
        let mut btn = Node::new(Role::Button);
        btn.set_label(*label);
        btn.add_action(Action::Click);
        btn.add_action(Action::Focus);
        let x0 = i as f64 * 120.0;
        btn.set_bounds(Rect::new(x0, 58.0, x0 + 116.0, 92.0));
        nodes.push((*id, btn));
        tb_children.push(*id);
    }
    let mut toolbar = Node::new(Role::Toolbar);
    toolbar.set_label("Document Toolbar");
    toolbar.set_bounds(Rect::new(0.0, 58.0, win_w, 92.0));
    toolbar.set_children(tb_children);
    nodes.push((NODE_TOOLBAR, toolbar));
    root_children.push(NODE_TOOLBAR);

    // 4. Main Document / Workspace Region + Accessible Page Text
    let doc_top = 92.0;
    let doc_bottom = (win_h - 28.0).max(doc_top + 1.0);
    let (doc_label, text_lines) = extract_active_view_accessible_text(app);
    let mut text_children = Vec::with_capacity(text_lines.len());
    let line_h = 20.0;
    for (idx, line) in text_lines.into_iter().enumerate() {
        let id = NodeId(NODE_TEXT_BASE + idx as u64);
        let mut p = Node::new(Role::Label);
        p.set_label(line);
        let y0 = doc_top + idx as f64 * line_h;
        p.set_bounds(Rect::new(16.0, y0, (win_w - 16.0).max(32.0), y0 + line_h));
        nodes.push((id, p));
        text_children.push(id);
    }
    let mut doc_node = Node::new(Role::Document);
    doc_node.set_label(doc_label);
    doc_node.add_action(Action::Focus);
    doc_node.set_bounds(Rect::new(0.0, doc_top, win_w, doc_bottom));
    doc_node.set_children(text_children);
    nodes.push((NODE_DOCUMENT, doc_node));
    root_children.push(NODE_DOCUMENT);

    // 5. Active Modal / Prompt Dialog (if any)
    let mut modal_focus: Option<NodeId> = None;
    if let Some((modal_title, input_value)) = active_modal_summary(app) {
        let mut modal_children = Vec::with_capacity(2);
        if let Some((input_label, current_val, is_password)) = input_value {
            let role = if is_password {
                Role::PasswordInput
            } else {
                Role::TextInput
            };
            let mut input_node = Node::new(role);
            input_node.set_label(input_label);
            input_node.set_value(current_val);
            input_node.add_action(Action::Focus);
            input_node.add_action(Action::SetValue);
            input_node.set_bounds(Rect::new(win_w * 0.25, win_h * 0.35, win_w * 0.75, win_h * 0.35 + 36.0));
            nodes.push((NODE_MODAL_INPUT, input_node));
            modal_children.push(NODE_MODAL_INPUT);
            modal_focus = Some(NODE_MODAL_INPUT);
        } else {
            modal_focus = Some(NODE_MODAL);
        }

        let mut cancel_btn = Node::new(Role::Button);
        cancel_btn.set_label("Close Dialog");
        cancel_btn.add_action(Action::Click);
        cancel_btn.add_action(Action::Focus);
        cancel_btn.set_bounds(Rect::new(win_w * 0.65, win_h * 0.45, win_w * 0.75, win_h * 0.45 + 32.0));
        nodes.push((NODE_MODAL_CANCEL, cancel_btn));
        modal_children.push(NODE_MODAL_CANCEL);

        let mut modal = Node::new(Role::Dialog);
        modal.set_label(modal_title);
        modal.add_action(Action::Focus);
        modal.set_bounds(Rect::new(win_w * 0.2, win_h * 0.25, win_w * 0.8, win_h * 0.75));
        modal.set_children(modal_children);
        nodes.push((NODE_MODAL, modal));
        root_children.push(NODE_MODAL);
    }

    // 6. Status Bar (Live::Polite so screen readers announce toast notices)
    let status_text = if let Some(notice) = app.status_notice.as_deref() {
        notice.to_string()
    } else if app.doc.is_some() || app.comic.doc.is_some() {
        let total = app.total_pages();
        let cur = if total > 0 { app.view.current_page_index + 1 } else { 0 };
        let pct = (app.view.zoom_level * 100.0).round() as i32;
        format!("Page {cur} of {total} • Zoom {pct}%")
    } else {
        "Ready".to_string()
    };
    let mut statusbar = Node::new(Role::Status);
    statusbar.set_label(status_text);
    statusbar.set_live(Live::Polite);
    statusbar.set_bounds(Rect::new(0.0, doc_bottom, win_w, win_h));
    nodes.push((NODE_STATUSBAR, statusbar));
    root_children.push(NODE_STATUSBAR);

    // 7. Root Window Node
    let root_title = {
        let last = app.last_window_title.borrow();
        if last.is_empty() {
            "MicroPDF".to_string()
        } else {
            last.clone()
        }
    };
    let mut root = Node::new(Role::Window);
    root.set_label(root_title);
    root.set_bounds(Rect::new(0.0, 0.0, win_w, win_h));
    root.set_children(root_children);
    nodes.push((NODE_ROOT, root));

    // Choose focus: active modal input/dialog > valid tracked focus > document region.
    let focus = modal_focus
        .or_else(|| {
            app.a11y_focused_node
                .filter(|fid| nodes.iter().any(|(id, _)| id == fid))
        })
        .unwrap_or(NODE_DOCUMENT);

    let mut tree_info = TreeInfo::new(NODE_ROOT);
    tree_info.toolkit_name = Some("MicroPDF".to_string());
    tree_info.toolkit_version = Some(env!("CARGO_PKG_VERSION").to_string());

    TreeUpdate {
        nodes,
        tree: Some(tree_info),
        tree_id: TreeId::ROOT,
        focus,
    }
}

/// Returns `(workspace_label, bounded_non_empty_lines)` for the active view.
fn extract_active_view_accessible_text(app: &PdfViewerApp<'_>) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    let mut total_bytes = 0usize;

    let mut push_line = |s: &str| {
        let trimmed = s.trim();
        if trimmed.is_empty()
            || lines.len() >= MAX_ACCESSIBLE_TEXT_LINES
            || total_bytes >= MAX_ACCESSIBLE_TEXT_BYTES
        {
            return;
        }
        total_bytes += trimmed.len();
        lines.push(trimmed.to_string());
    };

    if app.showing_today_tab {
        let label = "Today Dashboard".to_string();
        let active_tasks = app.vault.data.todos.iter().filter(|t| !t.done).count();
        push_line(&format!("Today View — {active_tasks} pending task(s)"));
        for todo in app.vault.data.todos.iter().take(25) {
            let state = if todo.done { "[Done]" } else { "[Todo]" };
            push_line(&format!("{state} {}", todo.text));
        }
        return (label, lines);
    }

    if app.showing_quran_tab {
        let label = format!("Quran Reader — Surah {}", app.quran.active_surah + 1);
        push_line(&label);
        return (label, lines);
    }

    if let Some(doc) = app.doc.as_ref() {
        let total = doc.pages().len();
        let cur_idx = app.view.current_page_index;
        let pct = (app.view.zoom_level * 100.0).round() as i32;
        let label = format!(
            "{} — Page {} of {}, Zoom {}%",
            app.filename_display(),
            cur_idx + 1,
            total,
            pct
        );
        if let Ok(page) = doc.pages().get(cur_idx as u16) {
            if let Ok(text_page) = page.text() {
                let all_text = text_page.all();
                for raw_line in all_text.lines() {
                    push_line(raw_line);
                }
            }
        }
        if lines.is_empty() {
            lines.push("No selectable text on this page (scanned or blank page).".to_string());
        }
        return (label, lines);
    }

    if let Some(editor) = app.md_editor.as_ref() {
        let label = format!(
            "{} — Text Editor ({} lines)",
            app.filename_display(),
            editor.lines.len()
        );
        for raw_line in editor.lines.iter().take(MAX_ACCESSIBLE_TEXT_LINES) {
            push_line(raw_line);
        }
        return (label, lines);
    }

    if let Some(src) = app.md_source.as_deref() {
        let label = format!("{} — Document Reader", app.filename_display());
        for raw_line in src.lines().take(MAX_ACCESSIBLE_TEXT_LINES) {
            push_line(raw_line);
        }
        return (label, lines);
    }

    if let Some(comic) = app.comic.doc.as_ref() {
        let label = format!(
            "{} — Comic Page {} of {}",
            app.filename_display(),
            app.view.current_page_index + 1,
            comic.page_count()
        );
        push_line(&label);
        return (label, lines);
    }

    let label = "MicroPDF Start Hub — Drop or open a PDF, EPUB, DOCX, Markdown, or CBZ file".to_string();
    push_line(&label);
    (label, lines)
}

/// Returns `(dialog_title, Option<(input_label, current_value, is_password)>)` if a modal or text prompt is open.
fn active_modal_summary(app: &PdfViewerApp<'_>) -> Option<(String, Option<(String, String, bool)>)> {
    if let Some(cp) = app.command_palette.as_ref() {
        return Some((
            "Command Palette".to_string(),
            Some(("Search commands".to_string(), cp.query.clone(), false)),
        ));
    }
    match &app.input_mode {
        InputMode::Normal => None,
        InputMode::SearchText { query_input } => Some((
            "Find in Document".to_string(),
            Some(("Search query".to_string(), query_input.clone(), false)),
        )),
        InputMode::JumpToPage { input } => Some((
            "Go to Page".to_string(),
            Some(("Page number".to_string(), input.clone(), false)),
        )),
        InputMode::PageTurnSpeed { input } => Some((
            "Page Turn Speed".to_string(),
            Some(("Milliseconds".to_string(), input.clone(), false)),
        )),
        InputMode::PasswordPrompt { .. } => Some((
            "Unlock Encrypted PDF".to_string(),
            Some(("Document password".to_string(), String::new(), true)),
        )),
        InputMode::EncryptPdfPrompt { .. } => Some((
            "Encrypt PDF with AES-256 Password".to_string(),
            Some(("New password".to_string(), String::new(), true)),
        )),
        InputMode::SignPdfPassphrasePrompt { .. } => Some((
            "Sign PDF with PKCS#12 Certificate".to_string(),
            Some(("Certificate passphrase".to_string(), String::new(), true)),
        )),
        _ => Some(("Dialog".to_string(), None)),
    }
}

/// Handles an incoming AccessKit [`ActionRequest`] from an OS assistive technology.
pub(super) fn handle_accessibility_action(app: &mut PdfViewerApp<'_>, req: ActionRequest) {
    match req.action {
        Action::Focus => {
            app.a11y_focused_node = Some(req.target_node);
        }
        Action::Click => {
            let raw = req.target_node.0;
            if (NODE_MENU_BASE..NODE_MENU_BASE + MenuCategory::ALL.len() as u64).contains(&raw) {
                let idx = (raw - NODE_MENU_BASE) as usize;
                let cat = MenuCategory::ALL[idx];
                app.open_menu = if app.open_menu == Some(cat) { None } else { Some(cat) };
            } else if req.target_node == NODE_TAB_TODAY {
                app.showing_today_tab = true;
                app.showing_quran_tab = false;
                app.showing_landing_tab = false;
            } else if raw >= NODE_TAB_BASE && raw < NODE_TEXT_BASE {
                let idx = (raw - NODE_TAB_BASE) as usize;
                if idx < app.tabs.len() {
                    app.switch_to_tab(idx);
                }
            } else if req.target_node == NODE_BTN_PREV_PAGE {
                app.step_pages_backward();
            } else if req.target_node == NODE_BTN_NEXT_PAGE {
                app.step_pages_forward();
            } else if req.target_node == NODE_BTN_ZOOM_OUT {
                let (cx, cy) = app
                    .window
                    .as_ref()
                    .map(|w| {
                        let s = w.inner_size();
                        (s.width as f64 * 0.5, s.height as f64 * 0.5)
                    })
                    .unwrap_or((400.0, 300.0));
                let next_zoom = (app.view.zoom_level / 1.15).clamp(0.25, 6.0);
                app.set_zoom_around_cursor(next_zoom, cx, cy);
            } else if req.target_node == NODE_BTN_ZOOM_IN {
                let (cx, cy) = app
                    .window
                    .as_ref()
                    .map(|w| {
                        let s = w.inner_size();
                        (s.width as f64 * 0.5, s.height as f64 * 0.5)
                    })
                    .unwrap_or((400.0, 300.0));
                let next_zoom = (app.view.zoom_level * 1.15).clamp(0.25, 6.0);
                app.set_zoom_around_cursor(next_zoom, cx, cy);
            } else if req.target_node == NODE_BTN_SEARCH {
                app.input_mode = InputMode::SearchText {
                    query_input: String::new(),
                };
            } else if req.target_node == NODE_BTN_PALETTE {
                app.open_command_palette();
            } else if req.target_node == NODE_MODAL_CANCEL {
                app.command_palette = None;
                app.input_mode = InputMode::Normal;
            }
        }
        Action::SetValue => {
            if req.target_node == NODE_MODAL_INPUT {
                if let Some(ActionData::Value(val)) = req.data {
                    let s = val.to_string();
                    if let Some(cp) = app.command_palette.as_mut() {
                        cp.query = s;
                        cp.selected = 0;
                    } else {
                        match &mut app.input_mode {
                            InputMode::SearchText { query_input } => *query_input = s,
                            InputMode::JumpToPage { input } => *input = s,
                            InputMode::PageTurnSpeed { input } => *input = s,
                            InputMode::PasswordPrompt { password_input, .. } => *password_input = s,
                            InputMode::EncryptPdfPrompt { password_input, .. } => {
                                *password_input = s
                            }
                            InputMode::SignPdfPassphrasePrompt {
                                passphrase_input, ..
                            } => *passphrase_input = s,
                            _ => {}
                        }
                    }
                }
            }
        }
        _ => {}
    }
    // Force an immediate accessibility tree push after any assistive-tech action
    app.a11y_last_fingerprint = 0;
}

/// Computes a fast state fingerprint of all accessibility-visible state so `push_a11y_tree_update`
/// skips full tree reconstruction and PDFium text extraction on hover/scroll/animation frames.
fn a11y_state_fingerprint(app: &PdfViewerApp<'_>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    app.showing_today_tab.hash(&mut h);
    app.showing_quran_tab.hash(&mut h);
    app.showing_landing_tab.hash(&mut h);
    app.active_tab.hash(&mut h);
    app.tabs.len().hash(&mut h);
    app.view.current_page_index.hash(&mut h);
    app.view.zoom_level.to_bits().hash(&mut h);
    app.history.undo_generation.hash(&mut h);
    app.history.has_unsaved_edits.hash(&mut h);
    app.open_menu.map(|m| m as u8).hash(&mut h);
    app.status_notice.hash(&mut h);
    app.a11y_focused_node.map(|n| n.0).hash(&mut h);
    app.quran.active_surah.hash(&mut h);
    app.vault.unlocked.hash(&mut h);
    app.vault.data.todos.len().hash(&mut h);
    std::mem::discriminant(&app.input_mode).hash(&mut h);
    if let Some((title, input_opt)) = active_modal_summary(app) {
        title.hash(&mut h);
        input_opt.hash(&mut h);
    }
    if let Some(w) = app.window.as_ref() {
        let sz = w.inner_size();
        sz.width.hash(&mut h);
        sz.height.hash(&mut h);
    }
    h.finish() | 1
}

impl<'a> PdfViewerApp<'a> {
    /// Pushes an updated accessibility tree if and only if an OS screen reader is active
    /// and accessibility-visible state has changed since the last push.
    pub(super) fn push_a11y_tree_update(&mut self) {
        if !self.a11y_active || self.a11y_adapter.is_none() {
            return;
        }
        let fp = a11y_state_fingerprint(self);
        if fp == self.a11y_last_fingerprint {
            return;
        }
        self.a11y_last_fingerprint = fp;
        let update = build_accessibility_tree(self);
        if let Some(adapter) = self.a11y_adapter.as_mut() {
            adapter.update_if_active(|| update);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::PdfEngine;
    use pdfium_render::prelude::*;

    #[test]
    fn test_phase5_accesskit_tree_and_actions_e2e() {
        let Ok(engine) = PdfEngine::new() else {
            return;
        };

        // Build a 2-page PDF with distinct text on each page
        let tmp = std::env::temp_dir().join(format!("micropdf_a11y_test_{}.pdf", std::process::id()));
        {
            let mut doc = engine.pdfium().unwrap().create_new_pdf().unwrap();
            let font = doc.fonts_mut().helvetica();

            let mut p1 = doc.pages_mut().create_page_at_end(PdfPagePaperSize::a4()).unwrap();
            let mut t1 = PdfPageTextObject::new(&doc, "Accessible Page One Heading", font, PdfPoints::new(16.0)).unwrap();
            t1.translate(PdfPoints::new(50.0), PdfPoints::new(720.0)).unwrap();
            p1.objects_mut().add_text_object(t1).unwrap();

            let mut p2 = doc.pages_mut().create_page_at_end(PdfPagePaperSize::a4()).unwrap();
            let mut t2 = PdfPageTextObject::new(&doc, "Accessible Page Two Summary", font, PdfPoints::new(16.0)).unwrap();
            t2.translate(PdfPoints::new(50.0), PdfPoints::new(720.0)).unwrap();
            p2.objects_mut().add_text_object(t2).unwrap();

            doc.save_to_file(&tmp).unwrap();
        }

        let mut app = PdfViewerApp::new(&engine, Some(tmp.clone())).unwrap();
        app.status_notice = Some("Loaded sample PDF".to_string());

        // 1. Build tree and verify structural invariants
        let update = build_accessibility_tree(&app);
        assert_eq!(update.tree_id, TreeId::ROOT);
        assert_eq!(update.tree.as_ref().unwrap().root, NODE_ROOT);
        let id_set: std::collections::HashSet<NodeId> = update.nodes.iter().map(|(id, _)| *id).collect();
        assert!(id_set.contains(&update.focus), "focus node must exist in tree");
        for (_, node) in &update.nodes {
            for child in node.children() {
                assert!(id_set.contains(child), "child {:?} missing from tree nodes", child);
            }
        }

        // Verify page 1 text and polite live status bar are exposed
        let has_p1_text = update.nodes.iter().any(|(_, n)| {
            n.role() == Role::Label
                && n.label().is_some_and(|l| l.contains("Accessible Page One Heading"))
        });
        assert!(has_p1_text, "Page 1 text must be exposed to screen readers");

        let status_node = update.nodes.iter().find(|(id, _)| *id == NODE_STATUSBAR).unwrap();
        assert_eq!(status_node.1.role(), Role::Status);
        assert_eq!(status_node.1.live(), Some(Live::Polite));
        assert_eq!(status_node.1.label(), Some("Loaded sample PDF"));

        // 2. Next Page action -> page 2 text exposed
        handle_accessibility_action(
            &mut app,
            ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: NODE_BTN_NEXT_PAGE,
                data: None,
            },
        );
        assert_eq!(app.view.current_page_index, 1);
        let update_p2 = build_accessibility_tree(&app);
        let has_p2_text = update_p2.nodes.iter().any(|(_, n)| {
            n.role() == Role::Label
                && n.label().is_some_and(|l| l.contains("Accessible Page Two Summary"))
        });
        assert!(has_p2_text, "Page 2 text must be exposed after Next Page action");

        // 3. Open Search modal via action -> Dialog & TextInput focused -> SetValue -> Cancel
        handle_accessibility_action(
            &mut app,
            ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: NODE_BTN_SEARCH,
                data: None,
            },
        );
        let update_search = build_accessibility_tree(&app);
        assert_eq!(update_search.focus, NODE_MODAL_INPUT);

        handle_accessibility_action(
            &mut app,
            ActionRequest {
                action: Action::SetValue,
                target_tree: TreeId::ROOT,
                target_node: NODE_MODAL_INPUT,
                data: Some(ActionData::Value("Summary".into())),
            },
        );
        let update_search2 = build_accessibility_tree(&app);
        let input_node = update_search2.nodes.iter().find(|(id, _)| *id == NODE_MODAL_INPUT).unwrap();
        assert_eq!(input_node.1.value(), Some("Summary"));

        handle_accessibility_action(
            &mut app,
            ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: NODE_MODAL_CANCEL,
                data: None,
            },
        );
        assert!(matches!(app.input_mode, InputMode::Normal));

        // 4. Menu click & Today tab click
        handle_accessibility_action(
            &mut app,
            ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: NodeId(NODE_MENU_BASE),
                data: None,
            },
        );
        assert_eq!(app.open_menu, Some(MenuCategory::File));

        handle_accessibility_action(
            &mut app,
            ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: NODE_TAB_TODAY,
                data: None,
            },
        );
        assert!(app.showing_today_tab);

        let _ = std::fs::remove_file(&tmp);
    }
}
