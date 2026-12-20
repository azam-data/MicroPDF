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
    compose_centered_transform, delete_page_object, hit_test_page_objects, index_page_objects,
    insert_image_object, transform_page_object, AffineMatrix, PageObjKind,
};
use pdfium_render::prelude::*;
use std::time::{Duration, Instant};

const DOUBLE_CLICK_MS: u64 = 450;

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
            hovered: None,
            drag: None,
            last_click: None,
        });
    }

    /// Exits `MouseMode::EditObject` and drops all cached object bounds (0 bytes idle RAM).
    pub(super) fn exit_object_edit_mode(&mut self) {
        self.object_editor = None;
        self.pending_insert_image_path = None;
        if matches!(self.mouse_mode, MouseMode::EditObject | MouseMode::InsertImage) {
            self.mouse_mode = MouseMode::Select;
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

        self.push_undo_snapshot();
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
        if let Some(ref mut oe) = self.object_editor {
            let hit = hit_test_page_objects(&oe.entries, px.value, py.value, 3.0);
            let now = Instant::now();
            if let Some(pos) = hit {
                let is_double = oe
                    .last_click
                    .is_some_and(|(prev_pos, t)| prev_pos == pos && now.duration_since(t) <= Duration::from_millis(DOUBLE_CLICK_MS));
                oe.last_click = Some((pos, now));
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
                        "Selected {} ({}) — Drag to move, handles to resize/rotate, Del to delete",
                        entry.kind.short_label(),
                        entry.label
                    ));
                }
            } else {
                oe.selected = None;
                oe.last_click = None;
            }
        }

        if let Some((p_idx, obj_idx, initial_text)) = open_text_edit {
            self.input_mode = InputMode::EditPageObjectText {
                page_idx: p_idx,
                obj_idx,
                text_input: initial_text,
            };
            self.status_notice = Some(
                "Edit Text Object: type replacement text and press Enter (Esc to cancel)".to_string(),
            );
        }
        self.update_title_bar();
        self.request_redraw();
        true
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
            Some((oe.page_idx, entry.index, drag))
        });

        let Some((page_idx, obj_idx, drag)) = commit_info else {
            self.request_redraw();
            return true;
        };

        let (mat, _, angle_deg) = compute_drag_transform(&drag, self.shift_pressed);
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
        self.update_title_bar();
        self.request_redraw();
        true
    }

    /// Nudges the selected object by `(dx_pt, dy_pt)` using zero-RAM command-pattern Undo.
    pub(super) fn object_editor_nudge_selected(&mut self, dx_pt: f32, dy_pt: f32) -> bool {
        if self.mouse_mode != MouseMode::EditObject {
            return false;
        }
        let target = self.object_editor.as_ref().and_then(|oe| {
            let entry = oe.entries.get(oe.selected?)?;
            Some((oe.page_idx, entry.index, entry.bounds))
        });
        let Some((page_idx, obj_idx, (l, b, r, t))) = target else {
            return false;
        };
        let mat = compose_centered_transform((l + r) * 0.5, (b + t) * 0.5, dx_pt, dy_pt, 1.0, 1.0, 0.0);
        if let Some(doc) = self.doc.as_mut() {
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

    /// Safely deletes the currently selected page object (`Delete` / `Backspace`).
    pub(super) fn object_editor_delete_selected(&mut self) -> bool {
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
        self.push_undo_snapshot();
        let res = self
            .doc
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("No open PDF"))
            .and_then(|doc| delete_page_object(doc, page_idx, obj_idx));
        match res {
            Ok(()) => {
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.clear();
                self.refresh_object_editor_index();
                if let Some(ref mut oe) = self.object_editor {
                    oe.selected = None;
                }
                self.status_notice = Some(format!("Deleted {kind_lbl} object (Ctrl+Z to undo)"));
            }
            Err(e) => {
                self.status_notice = Some(format!("Delete object failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
        true
    }

    /// Opens the inline text replacement prompt for the currently selected Text object (`E` / `Enter`).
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
        self.input_mode = InputMode::EditPageObjectText {
            page_idx,
            obj_idx,
            text_input: initial,
        };
        self.status_notice = Some(
            "Edit Text Object: type replacement text and press Enter (Esc to cancel)".to_string(),
        );
        self.update_title_bar();
        self.request_redraw();
        true
    }

    /// 60 FPS CPU overlay renderer for `MouseMode::EditObject` (hover outline, selection box,
    /// 8 resize handles, rotation stem + knob, and live drag preview).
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
                    let px = sx.clamp(8, (buf_w as i32 - pw as i32 - 8).max(8));
                    let py = (ry - ph as i32 - (6.0 * s) as i32).max(8);
                    fill_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, 5.0, theme.surface_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, 5.0, theme.accent);
                    draw_text_vcenter(buffer, buf_w, buf_h, px + (7.0 * s) as i32, py, ph, px + pw as i32 - 4, &pill_txt, lbl_sz, theme.text_primary, true);
                }
            }
        }
    }
}
