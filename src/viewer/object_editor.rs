//! Tier 2 Direct Page-Object Editor UI & controller (`MouseMode::EditObject` & `MouseMode::InsertImage`).
//!
//! Two-layer interaction model:
//! - Live Preview Layer (60 FPS): draws hover outlines, selection box, 8 resize handles,
//!   rotation stem+handle, and transformed preview outlines directly into the `softbuffer`
//!   pixel slice without ever re-rasterizing PDFium during mouse motion.
//! - Commit Layer: writes once to PDFium via `crate::page_edit` on `mouse_up` / `Delete` /
//!   `Enter` / Arrow nudge, pushing a 0-byte command-pattern `ObjectTransformUndo` for
//!   transforms (or a bounded `UndoSnapshot` for Delete / Insert / Text Replace).

use super::render::fill_rect_clipped;
use super::state::*;
use super::ui_draw::*;
use crate::page_edit::{
    align_page_objects, bring_object_to_front, compose_centered_transform, copy_page_object,
    delete_page_object, delete_page_objects_batch, hit_test_page_objects, index_page_objects,
    insert_image_object, inspect_text_object, paste_page_object, transform_page_object,
    transform_page_objects_batch, AffineMatrix, AlignKind, PageObjKind,
};
use pdfium_render::prelude::*;
use std::time::{Duration, Instant};

const DOUBLE_CLICK_MS: u64 = 450;

pub(super) const OBJECT_TEXT_FONTS: &[(&str, &str)] = &[
    ("Helvetica", "Helvetica (Built-in)"),
    ("Times Roman", "Times-Roman (Built-in)"),
    ("Courier", "Courier (Built-in)"),
];

pub(super) const OBJECT_TEXT_COLORS: &[(&str, (u8, u8, u8))] = &[
    ("Black", (17, 24, 39)),
    ("Blue", (29, 78, 216)),
    ("Red", (220, 38, 38)),
    ("Green", (22, 163, 74)),
    ("Orange", (234, 88, 12)),
    ("Purple", (124, 58, 237)),
    ("Slate", (71, 85, 105)),
    ("White", (255, 255, 255)),
];

pub(super) fn object_text_font_label(idx: usize) -> &'static str {
    OBJECT_TEXT_FONTS[idx % OBJECT_TEXT_FONTS.len()].0
}

pub(super) fn object_text_font_pdf_name(idx: usize) -> &'static str {
    OBJECT_TEXT_FONTS[idx % OBJECT_TEXT_FONTS.len()].1
}

pub(super) fn object_text_color_label(idx: usize) -> &'static str {
    OBJECT_TEXT_COLORS[idx % OBJECT_TEXT_COLORS.len()].0
}

pub(super) fn object_text_color_rgb(idx: usize) -> (u8, u8, u8) {
    OBJECT_TEXT_COLORS[idx % OBJECT_TEXT_COLORS.len()].1
}

pub(super) fn closest_object_text_color_idx(rgb: (u8, u8, u8)) -> usize {
    OBJECT_TEXT_COLORS
        .iter()
        .enumerate()
        .min_by_key(|(_, (_, (r, g, b)))| {
            let dr = rgb.0 as i32 - *r as i32;
            let dg = rgb.1 as i32 - *g as i32;
            let db = rgb.2 as i32 - *b as i32;
            dr * dr + dg * dg + db * db
        })
        .map(|(i, _)| i)
        .unwrap_or(0)
}

/// Computes `(delta_matrix, preview_bounds, angle_deg)` for an active drag operation.
pub(super) fn compute_drag_transform(
    drag: &ObjectDragOp,
    shift_pressed: bool,
) -> (AffineMatrix, (f32, f32, f32, f32), f32) {
    let (ol, ob, or, ot) = drag.orig_bounds;
    let ow = (or - ol).max(2.0);
    let oh = (ot - ob).max(2.0);
    let ocx = (ol + or) * 0.5;
    let ocy = (ob + ot) * 0.5;
    let dx = drag.cur_pdf.0 - drag.start_pdf.0;
    let dy = drag.cur_pdf.1 - drag.start_pdf.1;

    match drag.handle {
        ObjHandle::Move => {
            let m = compose_centered_transform(ocx, ocy, dx, dy, 1.0, 1.0, 0.0);
            (m, (ol + dx, ob + dy, or + dx, ot + dy), 0.0)
        }
        ObjHandle::Rotate => {
            let a0 = (drag.start_pdf.1 - ocy).atan2(drag.start_pdf.0 - ocx);
            let a1 = (drag.cur_pdf.1 - ocy).atan2(drag.cur_pdf.0 - ocx);
            let mut delta = a1 - a0;
            if shift_pressed {
                let step = 15.0f32.to_radians();
                delta = (delta / step).round() * step;
            }
            let m = compose_centered_transform(ocx, ocy, 0.0, 0.0, 1.0, 1.0, delta);
            (m, (ol, ob, or, ot), delta.to_degrees())
        }
        handle => {
            let (mut nl, mut nb, mut nr, mut nt) = (ol, ob, or, ot);
            match handle {
                ObjHandle::NW => { nl += dx; nt += dy; }
                ObjHandle::N  => { nt += dy; }
                ObjHandle::NE => { nr += dx; nt += dy; }
                ObjHandle::E  => { nr += dx; }
                ObjHandle::SE => { nr += dx; nb += dy; }
                ObjHandle::S  => { nb += dy; }
                ObjHandle::SW => { nl += dx; nb += dy; }
                ObjHandle::W  => { nl += dx; }
                _ => {}
            }
            // Enforce minimum 6 pt size so object never collapses or flips accidentally
            if nr - nl < 6.0 {
                if matches!(handle, ObjHandle::NW | ObjHandle::W | ObjHandle::SW) {
                    nl = nr - 6.0;
                } else {
                    nr = nl + 6.0;
                }
            }
            if nt - nb < 6.0 {
                if matches!(handle, ObjHandle::SW | ObjHandle::S | ObjHandle::SE) {
                    nb = nt - 6.0;
                } else {
                    nt = nb + 6.0;
                }
            }
            let mut sx = (nr - nl) / ow;
            let mut sy = (nt - nb) / oh;
            if shift_pressed
                && matches!(
                    handle,
                    ObjHandle::NW | ObjHandle::NE | ObjHandle::SE | ObjHandle::SW
                )
            {
                let u = sx.max(sy);
                sx = u;
                sy = u;
                let nw = ow * u;
                let nh = oh * u;
                if matches!(handle, ObjHandle::NW | ObjHandle::SW) {
                    nl = or - nw;
                } else {
                    nr = ol + nw;
                }
                if matches!(handle, ObjHandle::SW | ObjHandle::SE) {
                    nb = ot - nh;
                } else {
                    nt = ob + nh;
                }
            }
            let ncx = (nl + nr) * 0.5;
            let ncy = (nb + nt) * 0.5;
            let m = compose_centered_transform(ocx, ocy, ncx - ocx, ncy - ocy, sx, sy, 0.0);
            (m, (nl, nb, nr, nt), 0.0)
        }
    }
}

impl<'a> PdfViewerApp<'a> {
    /// Enters `MouseMode::EditObject` and builds the lightweight per-page object index.
    pub(super) fn enter_object_edit_mode(&mut self) {
        if self.doc.is_none() {
            return;
        }
        self.mouse_mode = MouseMode::EditObject;
        self.clear_text_selection();
        self.drag_start = None;
        self.pending_insert_image_path = None;
        self.refresh_object_editor_index();
        let count = self
            .object_editor
            .as_ref()
            .map_or(0, |oe| oe.entries.len());
        self.status_notice = Some(format!(
            "Edit Page Objects ({count} object(s) on page) — Click to select, Drag/Resize/Rotate, Dbl-click text to edit, Del to remove, Esc to exit"
        ));
        if self.ui_skin.is_docubench() {
            self.pdf_mode = PdfWorkspaceMode::Edit;
            self.open_inspector_panel(super::inspector::InspectorPanel::ObjectEdit(Default::default()));
            self.sync_object_edit_inspector_selection();
        }
        self.update_title_bar();
        self.request_redraw();
    }

    /// Re-indexes the currently visible page for `MouseMode::EditObject` (preserving selection when valid).
    pub(super) fn refresh_object_editor_index(&mut self) {
        let Some(doc) = self.doc.as_ref() else {
            self.object_editor = None;
            return;
        };
        let page_idx = self.view.current_page_index;
        let prev_sel_obj_idx = self.object_editor.as_ref().and_then(|oe| {
            if oe.page_idx == page_idx {
                oe.selected
                    .and_then(|pos| oe.entries.get(pos).map(|e| e.index))
            } else {
                None
            }
        });
        let entries = index_page_objects(doc, page_idx).unwrap_or_default();
        let selected = prev_sel_obj_idx
            .and_then(|oidx| entries.iter().position(|e| e.index == oidx));
        self.object_editor = Some(ObjectEditorState {
            page_idx,
            entries,
            selected,
            selected_extra: Vec::new(),
            hovered: None,
            drag: None,
            last_click: None,
        });
        self.sync_object_edit_inspector_selection();
    }

    /// Exits `MouseMode::EditObject` and drops all cached object bounds (0 bytes idle RAM).
    pub(super) fn exit_object_edit_mode(&mut self) {
        self.object_editor = None;
        self.pending_insert_image_path = None;
        if matches!(self.mouse_mode, MouseMode::EditObject | MouseMode::InsertImage) {
            self.mouse_mode = MouseMode::Select;
        }
        if matches!(self.inspector_panel, super::inspector::InspectorPanel::ObjectEdit(_)) {
            self.inspector_panel = super::inspector::InspectorPanel::None;
            self.inspector_scroll_y = 0.0;
            self.invalidate_page_caches();
        }
        self.update_title_bar();
        self.request_redraw();
    }

    /// Prompts for an image file and enters `MouseMode::InsertImage`.
    pub(super) fn start_insert_image_mode(&mut self) {
        if self.doc.is_none() {
            return;
        }
        let picked = rfd::FileDialog::new()
            .set_title("Choose Image to Insert onto PDF Page")
            .add_filter("Images", &["png", "jpg", "jpeg", "webp", "bmp"])
            .pick_file();
        if let Some(path) = picked {
            self.pending_insert_image_path = Some(path);
            self.mouse_mode = MouseMode::InsertImage;
            self.object_editor = None;
            self.clear_text_selection();
            self.drag_start = None;
            self.status_notice = Some(
                "Insert Image: drag a rectangle (or click) on the page to place the image (Esc to cancel)"
                    .to_string(),
            );
            self.update_title_bar();
            self.request_redraw();
        }
    }

    /// Commits a dragged/clicked image insertion and switches to `EditObject` with the new image selected.
    pub(super) fn commit_insert_image(&mut self, start_px: (f64, f64), end_px: (f64, f64)) {
        let Some(path) = self.pending_insert_image_path.take() else {
            self.mouse_mode = MouseMode::Select;
            return;
        };
        let (page_idx, target_rect) = if (end_px.0 - start_px.0).hypot(end_px.1 - start_px.1) < 8.0
        {
            // Single click -> place a 180×180 pt box centered on the click
            let Some((p, px, py)) = self.screen_point_to_pdf_point(end_px.0, end_px.1) else {
                self.mouse_mode = MouseMode::Select;
                return;
            };
            (p, (px.value - 90.0, py.value - 90.0, px.value + 90.0, py.value + 90.0))
        } else {
            let Some((p, rect)) = self.screen_drag_to_pdf_rect(start_px.0, start_px.1, end_px.0, end_px.1, false) else {
                self.mouse_mode = MouseMode::Select;
                return;
            };
            (
                p,
                (
                    rect.left().value,
                    rect.bottom().value,
                    rect.right().value,
                    rect.top().value,
                ),
            )
        };

        self.push_page_undo_snapshot(page_idx);
        let res = self
            .doc
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("No open PDF"))
            .and_then(|doc| insert_image_object(doc, page_idx, &path, target_rect));
        match res {
            Ok(new_idx) => {
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.clear();
                self.view.current_page_index = page_idx;
                self.mouse_mode = MouseMode::EditObject;
                self.refresh_object_editor_index();
                if let Some(ref mut oe) = self.object_editor {
                    oe.selected = oe.entries.iter().position(|e| e.index == new_idx);
                }
                self.status_notice = Some(
                    "Inserted image — drag to move, use handles to resize/rotate, Ctrl+Z to undo"
                        .to_string(),
                );
            }
            Err(e) => {
                let _ = self.history.undo_stack.pop_back();
                self.mouse_mode = MouseMode::Select;
                self.status_notice = Some(format!("Insert Image failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    /// Computes screen-space handle positions `(ObjHandle, cx, cy)` for a given PDF bounding box.
    fn screen_handles_for_bounds(
        &self,
        page_idx: u16,
        bounds: (f32, f32, f32, f32),
        sf: f64,
    ) -> Option<((i32, i32, u32, u32), [(ObjHandle, i32, i32); 9])> {
        let (l, b, r, t) = bounds;
        let rect = PdfRect::new_from_values(b, l, t, r);
        let (sx, sy, sw, sh) = self.pdf_rect_to_screen_rect(page_idx, rect)?;
        let x0 = sx;
        let x1 = sx + sw as i32;
        let xm = (x0 + x1) / 2;
        let y0 = sy;
        let y1 = sy + sh as i32;
        let ym = (y0 + y1) / 2;
        let rot_stem = (22.0 * sf).round() as i32;
        let handles = [
            (ObjHandle::NW, x0, y0),
            (ObjHandle::N, xm, y0),
            (ObjHandle::NE, x1, y0),
            (ObjHandle::E, x1, ym),
            (ObjHandle::SE, x1, y1),
            (ObjHandle::S, xm, y1),
            (ObjHandle::SW, x0, y1),
            (ObjHandle::W, x0, ym),
            (ObjHandle::Rotate, xm, y0 - rot_stem),
        ];
        Some(((sx, sy, sw, sh), handles))
    }

    /// 60 FPS pointer-move handler for `MouseMode::EditObject`. Never re-rasterizes PDFium.
    pub(super) fn handle_object_editor_move(&mut self, mx: f64, my: f64) -> bool {
        if self.mouse_mode != MouseMode::EditObject {
            return false;
        }
        // Re-index if the user scrolled/navigated to a different page
        let cur_page = self.view.current_page_index;
        if self.object_editor.as_ref().is_none_or(|oe| oe.page_idx != cur_page) {
            self.refresh_object_editor_index();
        }
        let Some((page_idx, px, py)) = self.screen_point_to_pdf_point(mx, my) else {
            return false;
        };
        if let Some(ref mut oe) = self.object_editor {
            if let Some(ref mut drag) = oe.drag {
                if page_idx == oe.page_idx {
                    drag.cur_pdf = (px.value, py.value);
                    self.request_redraw();
                    return true;
                }
            }
            if page_idx == oe.page_idx {
                let new_hov = hit_test_page_objects(&oe.entries, px.value, py.value, 3.0);
                if new_hov != oe.hovered {
                    oe.hovered = new_hov;
                    self.request_redraw();
                }
            }
        }
        true
    }

    /// Mouse-down handler for `MouseMode::EditObject`: hits selection handles first, then objects.
    pub(super) fn handle_object_editor_mouse_down(&mut self, mx: f64, my: f64, sf: f64) -> bool {
        if self.mouse_mode != MouseMode::EditObject {
            return false;
        }
        let Some((page_idx, px, py)) = self.screen_point_to_pdf_point(mx, my) else {
            return false;
        };
        if self.object_editor.as_ref().is_none_or(|oe| oe.page_idx != page_idx) {
            self.view.current_page_index = page_idx;
            self.refresh_object_editor_index();
        }

        // 1. Check if clicking one of the 9 handles on the currently selected object
        let handle_hit = self.object_editor.as_ref().and_then(|oe| {
            let sel = oe.selected?;
            let entry = oe.entries.get(sel)?;
            let (_, handles) = self.screen_handles_for_bounds(oe.page_idx, entry.bounds, sf)?;
            let rad = (8.0 * sf).max(6.0);
            for (h, hx, hy) in handles {
                if (mx - hx as f64).hypot(my - hy as f64) <= rad {
                    return Some((h, entry.bounds));
                }
            }
            None
        });

        if let Some((handle, orig_bounds)) = handle_hit {
            if let Some(ref mut oe) = self.object_editor {
                oe.drag = Some(ObjectDragOp {
                    handle,
                    start_pdf: (px.value, py.value),
                    cur_pdf: (px.value, py.value),
                    orig_bounds,
                });
            }
            self.request_redraw();
            return true;
        }

        // 2. Otherwise hit-test page objects in reverse z-order
        let mut open_text_edit: Option<(u16, usize, String)> = None;
        let shift_held = self.shift_pressed;
        if let Some(ref mut oe) = self.object_editor {
            let hit = hit_test_page_objects(&oe.entries, px.value, py.value, 3.0);
            let now = Instant::now();
            if let Some(pos) = hit {
                if shift_held && oe.selected.is_some() {
                    if oe.selected == Some(pos) {
                        oe.selected = oe.selected_extra.pop();
                    } else if let Some(ei) = oe.selected_extra.iter().position(|&p| p == pos) {
                        oe.selected_extra.remove(ei);
                    } else {
                        oe.selected_extra.push(pos);
                    }
                    let total = usize::from(oe.selected.is_some()) + oe.selected_extra.len();
                    self.status_notice = Some(format!(
                        "{total} object(s) selected — Drag/Arrows to move together, L/C/R/T/M/B to align, Del to remove"
                    ));
                } else {
                    let is_double = oe.last_click.is_some_and(|(prev_pos, t)| {
                        prev_pos == pos && now.duration_since(t) <= Duration::from_millis(DOUBLE_CLICK_MS)
                    });
                    oe.last_click = Some((pos, now));
                    if oe.selected != Some(pos) && !oe.selected_extra.contains(&pos) {
                        oe.selected_extra.clear();
                    }
                    oe.selected = Some(pos);
                    let entry = &oe.entries[pos];
                    if is_double && entry.kind == PageObjKind::Text {
                        open_text_edit = Some((
                            oe.page_idx,
                            entry.index,
                            entry.text_content.clone().unwrap_or_default(),
                        ));
                    } else {
                        oe.drag = Some(ObjectDragOp {
                            handle: ObjHandle::Move,
                            start_pdf: (px.value, py.value),
                            cur_pdf: (px.value, py.value),
                            orig_bounds: entry.bounds,
                        });
                        self.status_notice = Some(format!(
                            "Selected {} ({}) — Drag/Resize/Rotate, Ctrl+C/V/D Copy/Paste/Dup, ] Front, E Style/Text, Shift+Click Multi",
                            entry.kind.short_label(),
                            entry.label
                        ));
                    }
                }
            } else {
                oe.selected = None;
                oe.selected_extra.clear();
                oe.last_click = None;
            }
        }

        if let Some((p_idx, obj_idx, initial_text)) = open_text_edit {
            self.open_styled_text_object_prompt(p_idx, obj_idx, initial_text);
        }
        self.sync_object_edit_inspector_selection();
        self.update_title_bar();
        self.request_redraw();
        true
    }

    fn open_styled_text_object_prompt(&mut self, page_idx: u16, obj_idx: usize, fallback_text: String) {
        let (text_input, font_size_pt, color_idx) = self
            .doc
            .as_ref()
            .and_then(|doc| inspect_text_object(doc, page_idx, obj_idx).ok())
            .map(|st| {
                let txt = if st.text.is_empty() { fallback_text.clone() } else { st.text };
                (txt, st.font_size_pt.round().clamp(6.0, 144.0), closest_object_text_color_idx(st.color_rgb))
            })
            .unwrap_or((fallback_text, 12.0, 0));
        self.input_mode = InputMode::EditPageObjectText {
            page_idx,
            obj_idx,
            text_input,
            font_idx: 0,
            font_size_pt,
            color_idx,
        };
        self.status_notice = Some(
            "Edit Text & Style: Tab=Font, ↑/↓=Size, F2=Color, Enter=Apply, Esc=Cancel".to_string(),
        );
    }

    fn all_selected_obj_indices(oe: &ObjectEditorState) -> Vec<usize> {
        let mut out = Vec::new();
        if let Some(pos) = oe.selected {
            if let Some(e) = oe.entries.get(pos) {
                out.push(e.index);
            }
        }
        for &pos in &oe.selected_extra {
            if let Some(e) = oe.entries.get(pos) {
                if !out.contains(&e.index) {
                    out.push(e.index);
                }
            }
        }
        out
    }

    /// Mouse-up handler for `MouseMode::EditObject`: commits the transform once to PDFium.
    pub(super) fn handle_object_editor_mouse_up(&mut self) -> bool {
        if self.mouse_mode != MouseMode::EditObject {
            return false;
        }
        let commit_info = self.object_editor.as_mut().and_then(|oe| {
            let drag = oe.drag.take()?;
            let sel = oe.selected?;
            let entry = oe.entries.get(sel)?;
            let moved_dist = (drag.cur_pdf.0 - drag.start_pdf.0)
                .hypot(drag.cur_pdf.1 - drag.start_pdf.1);
            if moved_dist < 0.5 {
                return None;
            }
            let all_ids = Self::all_selected_obj_indices(oe);
            Some((oe.page_idx, entry.index, all_ids, drag))
        });

        let Some((page_idx, obj_idx, all_ids, drag)) = commit_info else {
            self.request_redraw();
            return true;
        };

        let (mat, _, angle_deg) = compute_drag_transform(&drag, self.shift_pressed);
        if all_ids.len() > 1 && drag.handle == ObjHandle::Move {
            self.push_page_undo_snapshot(page_idx);
            if let Some(doc) = self.doc.as_mut() {
                match transform_page_objects_batch(doc, page_idx, &all_ids, mat) {
                    Ok(()) => {
                        self.invalidate_page_caches();
                        self.grid.thumbnail_cache.clear();
                        self.refresh_object_editor_index();
                        self.status_notice = Some(format!(
                            "Moved {} objects on Page {} (Ctrl+Z to undo)",
                            all_ids.len(),
                            page_idx + 1
                        ));
                    }
                    Err(e) => {
                        let _ = self.history.undo_stack.pop_back();
                        self.status_notice = Some(format!("Batch move failed: {e}"));
                    }
                }
            }
        } else {
            let res = self
                .doc
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("No open PDF"))
                .and_then(|doc| transform_page_object(doc, page_idx, obj_idx, mat));

            match res {
                Ok(inv) => {
                    self.push_object_transform_undo(page_idx, obj_idx, mat, inv);
                    self.invalidate_page_caches();
                    self.grid.thumbnail_cache.clear();
                    self.refresh_object_editor_index();
                    let verb = match drag.handle {
                        ObjHandle::Move => "Moved object".to_string(),
                        ObjHandle::Rotate => format!("Rotated object {:.0}°", angle_deg),
                        _ => "Resized object".to_string(),
                    };
                    self.status_notice = Some(format!("{verb} (Ctrl+Z to undo)"));
                }
                Err(e) => {
                    self.status_notice = Some(format!("Object transform failed: {e}"));
                }
            }
        }
        self.update_title_bar();
        self.request_redraw();
        true
    }

    /// Nudges the selected object(s) by `(dx_pt, dy_pt)`.
    pub(super) fn object_editor_nudge_selected(&mut self, dx_pt: f32, dy_pt: f32) -> bool {
        if self.mouse_mode != MouseMode::EditObject {
            return false;
        }
        let target = self.object_editor.as_ref().and_then(|oe| {
            let entry = oe.entries.get(oe.selected?)?;
            Some((oe.page_idx, entry.index, Self::all_selected_obj_indices(oe), entry.bounds))
        });
        let Some((page_idx, obj_idx, all_ids, (l, b, r, t))) = target else {
            return false;
        };
        let mat = compose_centered_transform((l + r) * 0.5, (b + t) * 0.5, dx_pt, dy_pt, 1.0, 1.0, 0.0);
        if all_ids.len() > 1 {
            self.push_page_undo_snapshot(page_idx);
            if let Some(doc) = self.doc.as_mut() {
                if transform_page_objects_batch(doc, page_idx, &all_ids, mat).is_ok() {
                    self.invalidate_page_caches();
                    self.grid.thumbnail_cache.clear();
                    self.refresh_object_editor_index();
                    self.update_title_bar();
                    self.request_redraw();
                } else {
                    let _ = self.history.undo_stack.pop_back();
                }
            }
        } else if let Some(doc) = self.doc.as_mut() {
            if let Ok(inv) = transform_page_object(doc, page_idx, obj_idx, mat) {
                self.push_object_transform_undo(page_idx, obj_idx, mat, inv);
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.clear();
                self.refresh_object_editor_index();
                self.update_title_bar();
                self.request_redraw();
            }
        }
        true
    }

    /// Safely deletes the currently selected page object(s) (`Delete` / `Backspace`).
    pub(super) fn object_editor_delete_selected(&mut self) -> bool {
        if self.mouse_mode != MouseMode::EditObject {
            return false;
        }
        let target = self.object_editor.as_ref().and_then(|oe| {
            let entry = oe.entries.get(oe.selected?)?;
            Some((
                oe.page_idx,
                entry.index,
                Self::all_selected_obj_indices(oe),
                entry.kind.short_label(),
            ))
        });
        let Some((page_idx, obj_idx, all_ids, kind_lbl)) = target else {
            return false;
        };
        self.push_page_undo_snapshot(page_idx);
        let res = if all_ids.len() > 1 {
            self.doc
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("No open PDF"))
                .and_then(|doc| delete_page_objects_batch(doc, page_idx, &all_ids))
                .map(|n| format!("Deleted {n} objects (Ctrl+Z to undo)"))
        } else {
            self.doc
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("No open PDF"))
                .and_then(|doc| delete_page_object(doc, page_idx, obj_idx))
                .map(|()| format!("Deleted {kind_lbl} object (Ctrl+Z to undo)"))
        };
        match res {
            Ok(msg) => {
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.clear();
                self.refresh_object_editor_index();
                if let Some(ref mut oe) = self.object_editor {
                    oe.selected = None;
                    oe.selected_extra.clear();
                }
                self.status_notice = Some(msg);
            }
            Err(e) => {
                let _ = self.history.undo_stack.pop_back();
                self.status_notice = Some(format!("Delete object failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
        true
    }

    /// Opens the inline text & style editor for the currently selected Text object (`E` / `Enter`).
    pub(super) fn object_editor_edit_selected_text(&mut self) -> bool {
        if self.mouse_mode != MouseMode::EditObject {
            return false;
        }
        let target = self.object_editor.as_ref().and_then(|oe| {
            let entry = oe.entries.get(oe.selected?)?;
            if entry.kind != PageObjKind::Text {
                return None;
            }
            Some((
                oe.page_idx,
                entry.index,
                entry.text_content.clone().unwrap_or_default(),
            ))
        });
        let Some((page_idx, obj_idx, initial)) = target else {
            return false;
        };
        self.open_styled_text_object_prompt(page_idx, obj_idx, initial);
        self.update_title_bar();
        self.request_redraw();
        true
    }

    /// Copies the primary selected object into `self.object_clipboard` (`Ctrl+C`).
    /// Returns `true` if a copy succeeded (or `false` if not in EditObject mode, nothing selected, or copy failed).
    pub(super) fn object_editor_copy_selected(&mut self) -> bool {
        if self.mouse_mode != MouseMode::EditObject {
            return false;
        }
        let target = self.object_editor.as_ref().and_then(|oe| {
            let entry = oe.entries.get(oe.selected?)?;
            Some((oe.page_idx, entry.index, entry.kind.short_label()))
        });
        let Some((page_idx, obj_idx, kind_lbl)) = target else {
            return false;
        };
        let mut copied_ok = false;
        if let Some(doc) = self.doc.as_ref() {
            match copy_page_object(doc, page_idx, obj_idx) {
                Ok(copied) => {
                    self.object_clipboard = Some(copied);
                    self.status_notice = Some(format!(
                        "Copied {kind_lbl} object — press Ctrl+V to paste on any page"
                    ));
                    copied_ok = true;
                }
                Err(e) => {
                    self.status_notice = Some(format!("Copy object failed: {e}"));
                }
            }
        }
        self.update_title_bar();
        self.request_redraw();
        copied_ok
    }

    /// Pastes `self.object_clipboard` onto the current page (`Ctrl+V`).
    pub(super) fn object_editor_paste(&mut self) -> bool {
        if self.mouse_mode != MouseMode::EditObject {
            return false;
        }
        let Some(copied) = self.object_clipboard.clone() else {
            self.status_notice = Some("Object clipboard is empty (press Ctrl+C on a selected object first)".to_string());
            self.request_redraw();
            return true;
        };
        let page_idx = self.view.current_page_index;
        self.push_page_undo_snapshot(page_idx);
        let res = self
            .doc
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("No open PDF"))
            .and_then(|doc| paste_page_object(doc, page_idx, &copied, 12.0, -12.0));
        match res {
            Ok(new_idx) => {
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.clear();
                self.refresh_object_editor_index();
                if let Some(ref mut oe) = self.object_editor {
                    oe.selected = oe.entries.iter().position(|e| e.index == new_idx);
                    oe.selected_extra.clear();
                }
                self.status_notice = Some(format!(
                    "Pasted object onto Page {} (Ctrl+Z to undo)",
                    page_idx + 1
                ));
            }
            Err(e) => {
                let _ = self.history.undo_stack.pop_back();
                self.status_notice = Some(format!("Paste object failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
        true
    }

    /// Duplicates the selected object in place (`Ctrl+D`).
    pub(super) fn object_editor_duplicate_selected(&mut self) -> bool {
        if !self.object_editor_copy_selected() {
            return false;
        }
        self.object_editor_paste()
    }

    /// Brings the selected object to the topmost z-order (`]`).
    pub(super) fn object_editor_bring_to_front(&mut self) -> bool {
        if self.mouse_mode != MouseMode::EditObject {
            return false;
        }
        let target = self.object_editor.as_ref().and_then(|oe| {
            let entry = oe.entries.get(oe.selected?)?;
            Some((oe.page_idx, entry.index))
        });
        let Some((page_idx, obj_idx)) = target else {
            return false;
        };
        self.push_page_undo_snapshot(page_idx);
        let res = self
            .doc
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("No open PDF"))
            .and_then(|doc| bring_object_to_front(doc, page_idx, obj_idx));
        match res {
            Ok(new_idx) => {
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.clear();
                self.refresh_object_editor_index();
                if let Some(ref mut oe) = self.object_editor {
                    oe.selected = oe.entries.iter().position(|e| e.index == new_idx);
                    oe.selected_extra.clear();
                }
                self.status_notice = Some("Brought object to front (Ctrl+Z to undo)".to_string());
            }
            Err(e) => {
                let _ = self.history.undo_stack.pop_back();
                self.status_notice = Some(format!("Bring to front failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
        true
    }

    /// Aligns 2+ selected objects along `align` (`L`, `C`, `R`, `T`, `M`, `B`).
    pub(super) fn object_editor_align_selected(&mut self, align: AlignKind) -> bool {
        if self.mouse_mode != MouseMode::EditObject {
            return false;
        }
        let target = self.object_editor.as_ref().and_then(|oe| {
            let ids = Self::all_selected_obj_indices(oe);
            if ids.len() < 2 {
                return None;
            }
            Some((oe.page_idx, ids))
        });
        let Some((page_idx, ids)) = target else {
            return false;
        };
        self.push_page_undo_snapshot(page_idx);
        let res = self
            .doc
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("No open PDF"))
            .and_then(|doc| align_page_objects(doc, page_idx, &ids, align));
        match res {
            Ok(moved) => {
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.clear();
                self.refresh_object_editor_index();
                self.status_notice = Some(format!(
                    "Aligned {moved} object(s) ({align:?}) — Ctrl+Z to undo"
                ));
            }
            Err(e) => {
                let _ = self.history.undo_stack.pop_back();
                self.status_notice = Some(format!("Align objects failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
        true
    }

    /// 60 FPS CPU overlay renderer for `MouseMode::EditObject` (hover outline, selection box,
    /// 8 resize handles, rotation stem + knob, and live drag preview).
    #[inline(never)]
    pub(super) fn draw_object_editor_overlay(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) {
        if self.mouse_mode != MouseMode::EditObject || !self.view.view_mode.is_page_view() {
            return;
        }
        let Some(ref oe) = self.object_editor else {
            return;
        };
        let theme = self.ui_theme();
        let s = sf as f32;
        let lbl_sz = (10.0 * s).clamp(9.0, 20.0);

        // 0. Secondary multi-selected object outlines
        for &extra_pos in &oe.selected_extra {
            if let Some(entry) = oe.entries.get(extra_pos) {
                let (l, b, r, t) = entry.bounds;
                let rect = PdfRect::new_from_values(b, l, t, r);
                if let Some((sx, sy, sw, sh)) = self.pdf_rect_to_screen_rect(oe.page_idx, rect) {
                    stroke_rounded_rect(buffer, buf_w, buf_h, sx, sy, sw, sh, 2.0, theme.accent);
                }
            }
        }

        // 1. Subtle hover outline (when hovering an unselected object)
        if let Some(hov_pos) = oe.hovered {
            if oe.selected != Some(hov_pos) && oe.drag.is_none() {
                if let Some(entry) = oe.entries.get(hov_pos) {
                    let (l, b, r, t) = entry.bounds;
                    let rect = PdfRect::new_from_values(b, l, t, r);
                    if let Some((sx, sy, sw, sh)) = self.pdf_rect_to_screen_rect(oe.page_idx, rect) {
                        stroke_rounded_rect(buffer, buf_w, buf_h, sx, sy, sw, sh, 2.0, theme.accent);
                        let tag = entry.kind.short_label();
                        let tw = measure_text(tag, lbl_sz, true).ceil() as u32 + (10.0 * s) as u32;
                        let th = (18.0 * s).round() as u32;
                        let ty = (sy - th as i32 - 2).max(0);
                        fill_rounded_rect(buffer, buf_w, buf_h, sx, ty, tw, th, 4.0, theme.surface_bg);
                        stroke_rounded_rect(buffer, buf_w, buf_h, sx, ty, tw, th, 4.0, theme.accent);
                        draw_text_vcenter(buffer, buf_w, buf_h, sx + (5.0 * s) as i32, ty, th, sx + tw as i32, tag, lbl_sz, theme.accent, true);
                    }
                }
            }
        }

        // 2. Selected object box + 8 resize handles + rotation handle (with live drag preview!)
        if let Some(sel_pos) = oe.selected {
            if let Some(entry) = oe.entries.get(sel_pos) {
                let (draw_bounds, angle_deg) = if let Some(ref drag) = oe.drag {
                    let (_, pb, deg) = compute_drag_transform(drag, self.shift_pressed);
                    (pb, deg)
                } else {
                    (entry.bounds, 0.0)
                };

                if let Some(((sx, sy, sw, sh), handles)) =
                    self.screen_handles_for_bounds(oe.page_idx, draw_bounds, sf)
                {
                    // Outer selection border (2px thick via nested strokes)
                    stroke_rounded_rect(buffer, buf_w, buf_h, sx, sy, sw, sh, 2.0, theme.accent);
                    if sw > 2 && sh > 2 {
                        stroke_rounded_rect(
                            buffer,
                            buf_w,
                            buf_h,
                            sx + 1,
                            sy + 1,
                            sw - 2,
                            sh - 2,
                            1.5,
                            theme.accent,
                        );
                    }

                    // Stem from top-center N handle to Rotate handle
                    let (_, nx, ny) = handles[1];
                    let (_, _rx, ry) = handles[8];
                    let stem_h = (ny - ry).max(1) as u32;
                    fill_rect_clipped(buffer, buf_w, buf_h, nx, ry, 2, stem_h, theme.accent);

                    // Draw 8 square resize handles + 1 circular rotate handle
                    let hs = (7.0 * s).round().max(5.0) as u32;
                    let half = (hs / 2) as i32;
                    for (idx, (_, hx, hy)) in handles.iter().enumerate() {
                        let rad = if idx == 8 { (hs as f32) * 0.5 } else { 2.0 };
                        let fill = if idx == 8 { theme.accent } else { 0x00FF_FFFF };
                        fill_rounded_rect(buffer, buf_w, buf_h, hx - half, hy - half, hs, hs, rad, fill);
                        stroke_rounded_rect(buffer, buf_w, buf_h, hx - half, hy - half, hs, hs, rad, theme.accent);
                    }

                    // Info pill above selection
                    let pill_txt = if angle_deg.abs() > 0.5 {
                        format!("{}  ({:.0}°)", entry.kind.short_label(), angle_deg)
                    } else if entry.kind == PageObjKind::Text {
                        format!("{}  (Dbl-click/E: Edit | Del: Remove)", entry.label)
                    } else {
                        format!("{}  (Del: Remove)", entry.label)
                    };
                    let pw = measure_text(&pill_txt, lbl_sz, true).ceil() as u32 + (14.0 * s) as u32;
                    let ph = (20.0 * s).round() as u32;
                    let canvas_right = self.canvas_right_px(buf_w, sf);
                    let px = sx.clamp(8, (canvas_right as i32 - pw as i32 - 8).max(8));
                    let py = (ry - ph as i32 - (6.0 * s) as i32).max(8);
                    fill_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, 5.0, theme.surface_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, 5.0, theme.accent);
                    draw_text_vcenter(buffer, buf_w, buf_h, px + (7.0 * s) as i32, py, ph, px + pw as i32 - 4, &pill_txt, lbl_sz, theme.text_primary, true);
                }
            }
        }
    }
}
