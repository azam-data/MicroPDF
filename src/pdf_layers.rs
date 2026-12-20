//! PDF Optional Content Groups (Layers / OCG) inspection and visibility toggling.
//!
//! Pure-Rust implementation on top of `lopdf` (zero new dependencies, zero idle RAM).
//! Reads `/OCProperties -> /OCGs` + `/D` (`/BaseState`, `/ON`, `/OFF`, `/Order`) from
//! the PDF Catalog and rewrites `/D` visibility arrays cleanly so PDFium renders the
//! updated layer state immediately on reload.

use anyhow::{anyhow, Result};
use lopdf::{Dictionary, Document, Object, ObjectId};
use std::collections::HashSet;

/// Metadata for a single PDF Optional Content Group (Layer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdfLayerInfo {
    /// Indirect PDF object ID `(obj_num, gen_num)` of the `/OCG` dictionary.
    pub obj_id: (u32, u16),
    /// Human-readable layer name from the OCG's `/Name` entry.
    pub name: String,
    /// Effective visibility in the default configuration `/D`.
    pub visible: bool,
}

/// Decodes a PDF string object (UTF-16BE with BOM or PDFDocEncoding/UTF-8) to a Rust `String`.
fn decode_pdf_string_bytes(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s).trim().to_string()
    } else if bytes.len() >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF {
        String::from_utf8_lossy(&bytes[3..]).trim().to_string()
    } else {
        String::from_utf8_lossy(bytes).trim().to_string()
    }
}

/// Resolves an object that may be an indirect `Reference` to its underlying `Dictionary`.
fn resolve_dict<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Dictionary> {
    match obj {
        Object::Dictionary(d) => Some(d),
        Object::Reference(id) => doc.get_object(*id).ok().and_then(|o| o.as_dict().ok()),
        _ => None,
    }
}

/// Resolves an object that may be an indirect `Reference` to its underlying `Array`.
fn resolve_array<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a [Object]> {
    match obj {
        Object::Array(arr) => Some(arr.as_slice()),
        Object::Reference(id) => doc.get_object(*id).ok().and_then(|o| o.as_array().ok()).map(Vec::as_slice),
        _ => None,
    }
}

/// Collects indirect `ObjectId`s from a PDF array (dereferencing if needed).
fn collect_ref_ids(doc: &Document, dict: &Dictionary, key: &[u8]) -> Vec<ObjectId> {
    let Ok(val) = dict.get(key) else {
        return Vec::new();
    };
    let Some(arr) = resolve_array(doc, val) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| item.as_reference().ok())
        .collect()
}

/// Recursively collects OCG `ObjectId`s in `/Order` display sequence.
fn collect_order_ids(doc: &Document, arr: &[Object], out: &mut Vec<ObjectId>, seen: &mut HashSet<ObjectId>) {
    for item in arr {
        match item {
            Object::Reference(id) => {
                // Only include references that resolve to an OCG dictionary (not sub-arrays)
                if let Ok(obj) = doc.get_object(*id) {
                    if let Ok(sub_arr) = obj.as_array() {
                        collect_order_ids(doc, sub_arr, out, seen);
                    } else if obj.as_dict().is_ok() && seen.insert(*id) {
                        out.push(*id);
                    }
                }
            }
            Object::Array(sub_arr) => {
                collect_order_ids(doc, sub_arr, out, seen);
            }
            _ => {}
        }
    }
}

/// Lists all Optional Content Groups (Layers) defined in a PDF's `/OCProperties`.
///
/// Returns an empty `Vec` if the PDF has no layers or cannot be parsed.
pub fn list_pdf_layers(pdf_bytes: &[u8]) -> Vec<PdfLayerInfo> {
    let Ok(doc) = Document::load_mem(pdf_bytes) else {
        return Vec::new();
    };
    let Ok(catalog) = doc.catalog() else {
        return Vec::new();
    };
    let Ok(oc_props_obj) = catalog.get(b"OCProperties") else {
        return Vec::new();
    };
    let Some(oc_props) = resolve_dict(&doc, oc_props_obj) else {
        return Vec::new();
    };

    let all_ocgs = collect_ref_ids(&doc, oc_props, b"OCGs");
    if all_ocgs.is_empty() {
        return Vec::new();
    }
    let valid_set: HashSet<ObjectId> = all_ocgs.iter().copied().collect();

    // Parse default configuration dictionary `/D`
    let d_dict = oc_props
        .get(b"D")
        .ok()
        .and_then(|o| resolve_dict(&doc, o));

    let base_state_off = d_dict
        .and_then(|d| d.get(b"BaseState").ok())
        .and_then(|o| o.as_name().ok())
        .map(|n| n == b"OFF")
        .unwrap_or(false);

    let on_set: HashSet<ObjectId> = d_dict
        .map(|d| collect_ref_ids(&doc, d, b"ON").into_iter().collect())
        .unwrap_or_default();
    let off_set: HashSet<ObjectId> = d_dict
        .map(|d| collect_ref_ids(&doc, d, b"OFF").into_iter().collect())
        .unwrap_or_default();

    // Prefer `/D -> /Order` sequence when present, then append any remaining OCGs from `/OCGs`.
    let mut ordered_ids: Vec<ObjectId> = Vec::with_capacity(all_ocgs.len());
    let mut seen: HashSet<ObjectId> = HashSet::with_capacity(all_ocgs.len());
    if let Some(d) = d_dict {
        if let Ok(order_obj) = d.get(b"Order") {
            if let Some(order_arr) = resolve_array(&doc, order_obj) {
                collect_order_ids(&doc, order_arr, &mut ordered_ids, &mut seen);
            }
        }
    }
    // Keep only IDs that belong to `/OCGs`, then append any omitted OCGs.
    ordered_ids.retain(|id| valid_set.contains(id));
    seen.retain(|id| valid_set.contains(id));
    for id in all_ocgs {
        if seen.insert(id) {
            ordered_ids.push(id);
        }
    }

    let mut result = Vec::with_capacity(ordered_ids.len());
    for (idx, id) in ordered_ids.into_iter().enumerate() {
        let name = doc
            .get_object(id)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .and_then(|d| d.get(b"Name").ok())
            .and_then(|o| o.as_str().ok())
            .map(decode_pdf_string_bytes)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Layer {}", idx + 1));

        let visible = if off_set.contains(&id) {
            false
        } else if on_set.contains(&id) {
            true
        } else {
            !base_state_off
        };

        result.push(PdfLayerInfo {
            obj_id: id,
            name,
            visible,
        });
    }
    result
}

/// Helper that mutates `/OCProperties -> /D` (whether direct or indirect) via `mutate_fn`
/// and returns the serialized PDF bytes.
fn mutate_oc_default_config<F>(pdf_bytes: &[u8], mutate_fn: F) -> Result<Vec<u8>>
where
    F: FnOnce(&mut Dictionary, &[ObjectId]),
{
    let mut doc = Document::load_mem(pdf_bytes)
        .map_err(|e| anyhow!("Failed to parse PDF for layer edit: {e}"))?;

    let catalog_id = doc
        .trailer
        .get(b"Root")
        .and_then(|o| o.as_reference())
        .map_err(|_| anyhow!("PDF has no valid Root catalog"))?;

    // Inspect `/OCProperties` location (direct inside catalog vs indirect object).
    let (oc_props_indirect_id, d_indirect_id, all_ocgs) = {
        let catalog = doc
            .get_object(catalog_id)
            .and_then(|o| o.as_dict())
            .map_err(|_| anyhow!("PDF catalog is not a dictionary"))?;
        let oc_obj = catalog
            .get(b"OCProperties")
            .map_err(|_| anyhow!("This PDF does not contain Optional Content Groups (Layers)"))?;
        let oc_ref_id = oc_obj.as_reference().ok();
        let oc_dict = resolve_dict(&doc, oc_obj)
            .ok_or_else(|| anyhow!("Invalid /OCProperties dictionary"))?;
        let all_ocgs = collect_ref_ids(&doc, oc_dict, b"OCGs");
        if all_ocgs.is_empty() {
            return Err(anyhow!("This PDF has no layers in /OCProperties"));
        }
        let d_ref_id = oc_dict.get(b"D").ok().and_then(|o| o.as_reference().ok());
        (oc_ref_id, d_ref_id, all_ocgs)
    };

    // Dereference `/ON` and `/OFF` if they were stored as indirect arrays before mutating `/D`.
    let resolve_and_inline_on_off = |doc: &Document, d_dict: &mut Dictionary| {
        for key in [b"ON".as_slice(), b"OFF".as_slice()] {
            if let Ok(Object::Reference(arr_id)) = d_dict.get(key) {
                if let Ok(Object::Array(arr)) = doc.get_object(*arr_id) {
                    let cloned = arr.clone();
                    d_dict.set(key, Object::Array(cloned));
                }
            }
        }
    };

    if let Some(d_id) = d_indirect_id {
        let mut d_clone = doc
            .get_object(d_id)
            .and_then(|o| o.as_dict())
            .cloned()
            .unwrap_or_default();
        resolve_and_inline_on_off(&doc, &mut d_clone);
        mutate_fn(&mut d_clone, &all_ocgs);
        doc.objects.insert(d_id, Object::Dictionary(d_clone));
    } else if let Some(oc_id) = oc_props_indirect_id {
        let mut oc_clone = doc
            .get_object(oc_id)
            .and_then(|o| o.as_dict())
            .cloned()
            .unwrap_or_default();
        let mut d_clone = oc_clone
            .get(b"D")
            .ok()
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default();
        resolve_and_inline_on_off(&doc, &mut d_clone);
        mutate_fn(&mut d_clone, &all_ocgs);
        oc_clone.set("D", Object::Dictionary(d_clone));
        doc.objects.insert(oc_id, Object::Dictionary(oc_clone));
    } else {
        let mut cat_clone = doc
            .get_object(catalog_id)
            .and_then(|o| o.as_dict())
            .cloned()
            .map_err(|_| anyhow!("PDF catalog is not a dictionary"))?;
        let mut oc_clone = cat_clone
            .get(b"OCProperties")
            .ok()
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default();
        let mut d_clone = oc_clone
            .get(b"D")
            .ok()
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default();
        resolve_and_inline_on_off(&doc, &mut d_clone);
        mutate_fn(&mut d_clone, &all_ocgs);
        oc_clone.set("D", Object::Dictionary(d_clone));
        cat_clone.set("OCProperties", Object::Dictionary(oc_clone));
        doc.objects.insert(catalog_id, Object::Dictionary(cat_clone));
    }

    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| anyhow!("Failed to serialize updated PDF layers: {e}"))?;
    Ok(out)
}

/// Toggles a single PDF Optional Content Group (Layer) on or off and returns updated PDF bytes.
pub fn set_pdf_layer_visibility_bytes(
    pdf_bytes: &[u8],
    target_id: (u32, u16),
    visible: bool,
) -> Result<Vec<u8>> {
    mutate_oc_default_config(pdf_bytes, |d_dict, _all_ocgs| {
        let mut on_ids: Vec<ObjectId> = d_dict
            .get(b"ON")
            .ok()
            .and_then(|o| o.as_array().ok())
            .map(|arr| {
                arr.iter()
                    .filter_map(|o| o.as_reference().ok())
                    .filter(|id| *id != target_id)
                    .collect()
            })
            .unwrap_or_default();
        let mut off_ids: Vec<ObjectId> = d_dict
            .get(b"OFF")
            .ok()
            .and_then(|o| o.as_array().ok())
            .map(|arr| {
                arr.iter()
                    .filter_map(|o| o.as_reference().ok())
                    .filter(|id| *id != target_id)
                    .collect()
            })
            .unwrap_or_default();

        if visible {
            on_ids.push(target_id);
        } else {
            off_ids.push(target_id);
        }

        d_dict.set(
            "ON",
            Object::Array(on_ids.into_iter().map(Object::Reference).collect()),
        );
        d_dict.set(
            "OFF",
            Object::Array(off_ids.into_iter().map(Object::Reference).collect()),
        );
    })
}

/// Sets all PDF Optional Content Groups (Layers) to visible (`true`) or hidden (`false`).
pub fn set_all_pdf_layers_visibility_bytes(pdf_bytes: &[u8], visible: bool) -> Result<Vec<u8>> {
    mutate_oc_default_config(pdf_bytes, |d_dict, all_ocgs| {
        if visible {
            d_dict.set("BaseState", Object::Name(b"ON".to_vec()));
            d_dict.set(
                "ON",
                Object::Array(all_ocgs.iter().copied().map(Object::Reference).collect()),
            );
            d_dict.set("OFF", Object::Array(Vec::new()));
        } else {
            d_dict.set("BaseState", Object::Name(b"OFF".to_vec()));
            d_dict.set("ON", Object::Array(Vec::new()));
            d_dict.set(
                "OFF",
                Object::Array(all_ocgs.iter().copied().map(Object::Reference).collect()),
            );
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::PdfEngine;
    use lopdf::{dictionary, Stream};

    /// Builds a valid 1-page synthetic PDF with two OCG layers:
    /// - `"Red Banner"` (initially ON): draws a solid red rectangle
    /// - `"Blue Overlay"` (initially OFF): draws a solid blue rectangle
    fn build_two_layer_ocg_pdf() -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();

        let ocg_red_id = doc.add_object(dictionary! {
            "Type" => "OCG",
            "Name" => Object::string_literal("Red Banner"),
        });
        let ocg_blue_id = doc.add_object(dictionary! {
            "Type" => "OCG",
            "Name" => Object::string_literal("Blue Overlay"),
        });

        let content_bytes = b"q\n\
            /OC /OC1 BDC\n\
            1 0 0 rg\n\
            50 50 400 400 re f\n\
            EMC\n\
            /OC /OC2 BDC\n\
            0 0 1 rg\n\
            50 50 400 400 re f\n\
            EMC\n\
            Q\n"
            .to_vec();
        let content_id = doc.add_object(Stream::new(dictionary! {}, content_bytes));

        let resources = dictionary! {
            "Properties" => dictionary! {
                "OC1" => ocg_red_id,
                "OC2" => ocg_blue_id,
            },
        };

        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 500.into(), 500.into()],
            "Contents" => content_id,
            "Resources" => resources,
        });

        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );

        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
            "OCProperties" => dictionary! {
                "OCGs" => vec![ocg_red_id.into(), ocg_blue_id.into()],
                "D" => dictionary! {
                    "BaseState" => "ON",
                    "ON" => vec![ocg_red_id.into()],
                    "OFF" => vec![ocg_blue_id.into()],
                    "Order" => vec![ocg_red_id.into(), ocg_blue_id.into()],
                },
            },
        });
        doc.trailer.set("Root", catalog_id);

        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).expect("save synthetic OCG PDF");
        bytes
    }

    /// Counts strongly red and strongly blue pixels in an RGB8 rendered page image.
    fn count_red_and_blue_pixels(rgb: &[u8]) -> (usize, usize) {
        let mut red = 0usize;
        let mut blue = 0usize;
        for px in rgb.chunks_exact(3) {
            let (r, g, b) = (px[0], px[1], px[2]);
            if r > 200 && g < 50 && b < 50 {
                red += 1;
            } else if b > 200 && r < 50 && g < 50 {
                blue += 1;
            }
        }
        (red, blue)
    }

    #[test]
    fn test_pdf_layers_list_toggle_and_pdfium_render() {
        use pdfium_render::prelude::PdfRenderConfig;

        let bytes = build_two_layer_ocg_pdf();

        // 1. Verify initial layer discovery
        let layers = list_pdf_layers(&bytes);
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[0].name, "Red Banner");
        assert!(layers[0].visible);
        assert_eq!(layers[1].name, "Blue Overlay");
        assert!(!layers[1].visible);

        // 2. Toggle Red OFF and Blue ON
        let step1 = set_pdf_layer_visibility_bytes(&bytes, layers[0].obj_id, false)
            .expect("hide Red Banner");
        let step2 = set_pdf_layer_visibility_bytes(&step1, layers[1].obj_id, true)
            .expect("show Blue Overlay");
        let updated = list_pdf_layers(&step2);
        assert!(!updated[0].visible);
        assert!(updated[1].visible);

        // 3. Hide All / Show All
        let hidden_all = set_all_pdf_layers_visibility_bytes(&step2, false).expect("hide all");
        assert!(list_pdf_layers(&hidden_all).iter().all(|l| !l.visible));
        let shown_all = set_all_pdf_layers_visibility_bytes(&hidden_all, true).expect("show all");
        assert!(list_pdf_layers(&shown_all).iter().all(|l| l.visible));

        // 4. Verify real PDFium renders the toggled layers accurately when PDFium is available
        if let Ok(engine) = PdfEngine::new() {
            let cfg = PdfRenderConfig::new().set_target_width(200);

            let doc_init = engine.load_pdf_from_bytes_safe(bytes.clone()).expect("load init");
            let img_init = doc_init.pages().get(0).unwrap().render_with_config(&cfg).unwrap().as_image().into_rgb8();
            let (r0, b0) = count_red_and_blue_pixels(img_init.as_raw());
            assert!(r0 > 1000 && b0 == 0, "Initial render should be Red only (r={r0}, b={b0})");

            let doc_swapped = engine.load_pdf_from_bytes_safe(step2).expect("load swapped");
            let img_swapped = doc_swapped.pages().get(0).unwrap().render_with_config(&cfg).unwrap().as_image().into_rgb8();
            let (r1, b1) = count_red_and_blue_pixels(img_swapped.as_raw());
            assert!(b1 > 1000 && r1 == 0, "Swapped render should be Blue only (r={r1}, b={b1})");

            let doc_none = engine.load_pdf_from_bytes_safe(hidden_all).expect("load hidden all");
            let img_none = doc_none.pages().get(0).unwrap().render_with_config(&cfg).unwrap().as_image().into_rgb8();
            let (r2, b2) = count_red_and_blue_pixels(img_none.as_raw());
            assert_eq!((r2, b2), (0, 0), "Hidden-all render should have no colored layers");
        }
    }
}
