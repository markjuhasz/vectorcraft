//! Ideogram's layout caption with boxes VectorCraft computes itself.
//!
//! Ideogram 4's JSON caption places each element with a `bbox` of `[y_min, x_min, y_max, x_max]`,
//! integers on a 0–1000 grid of the whole image, origin top left (its prompting guide). A language
//! model asked to write those numbers guesses them, and its guesses drift: the wrong size, the
//! wrong place, x and y swapped. Here every box comes from geometry instead, in the frame of the
//! very image sent to ComfyUI: the edit areas from their pixel boxes, the artwork's main objects
//! from their bounds. The model only describes them, keyed by element id ([`Element::id`]), and
//! [`assemble`] writes the caption: the keys in the order the model was trained on, our boxes in
//! every element, whatever boxes the model wrote dropped.

use image::{Rgba, RgbaImage};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::regions::{EditRegions, Rect, children, to_pixels};

/// The most elements a caption lists: Ideogram may drop the last ones of a long caption.
pub const MAX_ELEMENTS: usize = 16;

/// An object smaller than this share of the frame on both sides is left out of the list.
const MIN_SIDE: f64 = 0.03;

/// An object covering at least this share of the frame is the background, not an element.
const BACKGROUND_SHARE: f64 = 0.9;

/// An object with at least this share of its box inside an edit area is left to that area.
const INSIDE_EDIT: f64 = 0.6;

/// The share of pixel box `a` that lies inside pixel box `b`.
fn inside_share(a: [u32; 4], b: [u32; 4]) -> f64 {
    let w = f64::from(a[2].min(b[2]).saturating_sub(a[0].max(b[0])));
    let h = f64::from(a[3].min(b[3]).saturating_sub(a[1].max(b[1])));
    let area = f64::from((a[2] - a[0]) * (a[3] - a[1])).max(1.0);
    w * h / area
}

/// A box on Ideogram's grid: `[y_min, x_min, y_max, x_max]`, 0–1000, min below max.
pub type GridBox = [u16; 4];

/// The grid box of the pixel box `[x0, y0, x1, y1]` of a `w` × `h` image: rounded outwards, so it
/// always holds the pixels, and at least one step across.
pub fn grid_box(px: [u32; 4], w: u32, h: u32) -> GridBox {
    let [x0, y0, x1, y1] = px;
    let lo = |v: u32, size: u32| ((f64::from(v) * 1000.0 / f64::from(size.max(1))) + 1e-9).floor().clamp(0.0, 999.0) as u16;
    let hi = |v: u32, size: u32| ((f64::from(v) * 1000.0 / f64::from(size.max(1))) - 1e-9).ceil().clamp(1.0, 1000.0) as u16;
    let (ymin, xmin) = (lo(y0, h), lo(x0, w));
    let (ymax, xmax) = (hi(y1, h).max(ymin + 1), hi(x1, w).max(xmin + 1));
    [ymin, xmin, ymax, xmax]
}

/// What an element is.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// An area to change, with its instruction.
    Edit { instruction: String },
    /// An object of the artwork that stays: its kind (Ellipse, Group, Text…) and fill, as hints.
    Kept { kind: String, fill: Option<String> },
}

/// One element of the caption: its id (`e1`, `e2`…), what it is, and its box.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub id: String,
    pub kind: Kind,
    pub bbox: GridBox,
    /// The box in the image's pixels, `[x0, y0, x1, y1]`.
    pub px: [u32; 4],
}

/// The elements of one render: its edit areas first (the model reads the first elements most
/// surely), then the largest objects of the artwork in `layers` (`document.inspect`'s) that the
/// frame shows, leaving out the `@ai-edit` layers, hidden ones, tiny objects and the background.
/// `frame` is the page area the `w` × `h` image shows. At most [`MAX_ELEMENTS`].
pub fn elements(regions: &EditRegions, layers: &[Value], frame: &Rect, w: u32, h: u32) -> Vec<Element> {
    let mut out: Vec<Element> = regions
        .regions
        .iter()
        .filter(|r| !r.comment.is_empty())
        .map(|r| Element {
            id: String::new(),
            kind: Kind::Edit { instruction: r.comment.clone() },
            bbox: grid_box(r.bbox_xyxy, w, h),
            px: r.bbox_xyxy,
        })
        .collect();
    let mut kept: Vec<(f64, Element)> = vec![];
    for layer in layers {
        let name = layer.get("name").and_then(Value::as_str).unwrap_or("");
        let visible = layer.get("visible").and_then(Value::as_bool).unwrap_or(true);
        if !visible || name.trim_start().to_lowercase().starts_with("@ai-edit") {
            continue;
        }
        for n in children(layer) {
            if n.get("visible").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            let Some(b) = n.get("bounds").and_then(Rect::from_json) else { continue };
            let Some(clipped) = b.intersect(frame) else { continue };
            let (fw, fh) = (clipped.width / frame.width, clipped.height / frame.height);
            if (fw < MIN_SIDE && fh < MIN_SIDE) || fw * fh >= BACKGROUND_SHARE {
                continue;
            }
            let px = to_pixels(&clipped, frame, w, h);
            if px[2] <= px[0] || px[3] <= px[1] {
                continue;
            }
            // An object mostly inside an area to change is what changes: listing it as kept too
            // would tell the model both.
            if out.iter().any(|e| inside_share(px, e.px) >= INSIDE_EDIT) {
                continue;
            }
            let kind = n.get("kind").and_then(Value::as_str).unwrap_or("Object").to_string();
            let fill = n.get("fill").and_then(Value::as_str).filter(|f| f.starts_with('#')).map(str::to_uppercase);
            kept.push((fw * fh, Element { id: String::new(), kind: Kind::Kept { kind, fill }, bbox: grid_box(px, w, h), px }));
        }
    }
    kept.sort_by(|a, b| b.0.total_cmp(&a.0));
    out.extend(kept.into_iter().map(|(_, e)| e));
    out.truncate(MAX_ELEMENTS);
    for (i, e) in out.iter_mut().enumerate() {
        e.id = format!("e{}", i + 1);
    }
    out
}

/// Where a grid box sits, in words.
pub fn place_words(b: &GridBox) -> &'static str {
    let cy = (f64::from(b[0]) + f64::from(b[2])) / 2000.0;
    let cx = (f64::from(b[1]) + f64::from(b[3])) / 2000.0;
    let third = |v: f64| {
        if v < 1.0 / 3.0 {
            0
        } else if v < 2.0 / 3.0 {
            1
        } else {
            2
        }
    };
    ["top left", "top", "top right", "left", "centre", "right", "bottom left", "bottom", "bottom right"][third(cy) * 3 + third(cx)]
}

/// The list of elements the model is given, one per line, with their fixed boxes.
pub fn element_list(elements: &[Element]) -> String {
    elements
        .iter()
        .map(|e| {
            let at = place_words(&e.bbox);
            let [y0, x0, y1, x1] = e.bbox;
            let size = format!("{}% wide, {}% tall", (x1 - x0).div_ceil(10), (y1 - y0).div_ceil(10));
            match &e.kind {
                Kind::Edit { instruction } => format!("{}: the area to change, {at} ({size}); change it: {instruction}", e.id),
                Kind::Kept { kind, fill } => {
                    let fill = fill.as_deref().map(|f| format!(", fill {f}")).unwrap_or_default();
                    format!("{}: an existing {kind}{fill}, {at} ({size}); it stays as it is", e.id)
                }
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The style description, its keys in Ideogram's order: `photo` for photographs, else `art_style`.
#[derive(Serialize)]
struct Style {
    #[serde(skip_serializing_if = "Option::is_none")]
    aesthetics: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lighting: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    photo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    medium: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    art_style: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    color_palette: Vec<String>,
}

#[derive(Serialize)]
struct Obj {
    #[serde(rename = "type")]
    kind: &'static str,
    bbox: GridBox,
    desc: String,
}

#[derive(Serialize)]
struct Composition {
    background: String,
    elements: Vec<Obj>,
}

#[derive(Serialize)]
struct Caption {
    high_level_description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    style_description: Option<Style>,
    compositional_deconstruction: Composition,
}

fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string)
}

/// A six-digit hex colour in capitals, or `None`.
fn hex(v: &Value) -> Option<String> {
    let s = v.as_str()?.trim();
    let digits = s.strip_prefix('#')?;
    (digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit())).then(|| format!("#{}", digits.to_uppercase()))
}

/// The style the model described, its keys put in order and checked: one of `photo` and
/// `art_style` (a photograph's medium keeps `photo`), six-digit colours, at most 16.
fn style_of(v: Option<&Value>) -> Option<Style> {
    let o = v?.as_object()?;
    let medium = text(o.get("medium"));
    let is_photo = medium.as_deref().is_some_and(|m| m.to_lowercase().contains("photo"));
    let (photo, art_style) = if is_photo { (text(o.get("photo")), None) } else { (None, text(o.get("art_style")).or_else(|| text(o.get("photo")))) };
    let color_palette = o.get("color_palette").and_then(Value::as_array).into_iter().flatten().filter_map(hex).take(16).collect();
    let style = Style { aesthetics: text(o.get("aesthetics")), lighting: text(o.get("lighting")), photo, medium, art_style, color_palette };
    (style.aesthetics.is_some() || style.medium.is_some() || style.art_style.is_some() || style.photo.is_some()).then_some(style)
}

/// What an element says when the model gave it nothing.
fn fallback_desc(e: &Element) -> String {
    match &e.kind {
        Kind::Edit { instruction } => instruction.clone(),
        Kind::Kept { kind, fill } => {
            let fill = fill.as_deref().map(|f| format!(" filled {f}")).unwrap_or_default();
            format!("The {}{fill} at the {} of the image, exactly as it is in image 1.", kind.to_lowercase(), place_words(&e.bbox))
        }
    }
}

/// The caption Ideogram reads, from what the model wrote (`described`: its JSON, or `None` when it
/// failed) and our elements: each element's box ours, its description the model's for its id, else
/// its instruction or what it is. Any box the model wrote is ignored. `request` is the user's
/// instruction, the caption's summary when the model wrote none.
pub fn assemble(described: Option<&Value>, elements: &[Element], request: &str) -> String {
    let d = described.and_then(Value::as_object).cloned().unwrap_or_else(Map::new);
    let descs = d.get("elements");
    let desc_of = |e: &Element| -> String {
        // An object that stays is described from what VectorCraft knows of it: a model asked to
        // describe several look-alike objects by id swaps them, which moves them in the caption.
        if matches!(e.kind, Kind::Kept { .. }) {
            return fallback_desc(e);
        }
        let by_id = match descs {
            Some(Value::Object(m)) => m.get(&e.id).and_then(|v| text(Some(v)).or_else(|| text(v.get("desc")))),
            // A list instead: the item that names the id.
            Some(Value::Array(a)) => a.iter().find(|i| i.get("id").and_then(Value::as_str) == Some(e.id.as_str())).and_then(|i| text(i.get("desc"))),
            _ => None,
        };
        by_id.unwrap_or_else(|| fallback_desc(e))
    };
    let caption = Caption {
        high_level_description: text(d.get("high_level_description")).unwrap_or_else(|| request.trim().to_string()),
        style_description: style_of(d.get("style_description")),
        compositional_deconstruction: Composition {
            background: text(d.get("background"))
                .or_else(|| text(d.get("compositional_deconstruction").and_then(|c| c.get("background"))))
                .unwrap_or_else(|| "The background exactly as in image 1.".to_string()),
            elements: elements.iter().map(|e| Obj { kind: "obj", bbox: e.bbox, desc: desc_of(e) }).collect(),
        },
    };
    serde_json::to_string(&caption).unwrap_or_default()
}

/// The image `png` with each element's box drawn on it (edit areas magenta, kept objects cyan), and
/// its id's number in dots in the corner: to check the boxes by eye.
pub fn overlay(png: &[u8], elements: &[Element]) -> crate::Result<Vec<u8>> {
    use image::ImageEncoder as _;
    let mut img: RgbaImage = image::load_from_memory(png).map_err(|e| crate::Error::Invalid(e.to_string()))?.to_rgba8();
    let (w, h) = img.dimensions();
    for (n, e) in elements.iter().enumerate() {
        let c = match e.kind {
            Kind::Edit { .. } => Rgba([230, 0, 126, 255]),
            Kind::Kept { .. } => Rgba([0, 170, 200, 255]),
        };
        let [x0, y0, x1, y1] = e.px;
        let (x1, y1) = (x1.min(w).saturating_sub(1), y1.min(h).saturating_sub(1));
        for t in 0..2 {
            for x in x0..=x1 {
                for y in [y0 + t, y1.saturating_sub(t)] {
                    if x < w && y < h {
                        img.put_pixel(x, y, c);
                    }
                }
            }
            for y in y0..=y1 {
                for x in [x0 + t, x1.saturating_sub(t)] {
                    if x < w && y < h {
                        img.put_pixel(x, y, c);
                    }
                }
            }
        }
        // The element's number as a row of 4 × 4 dots inside its top-left corner.
        for k in 0..=n as u32 {
            for dx in 0..4 {
                for dy in 0..4 {
                    let (x, y) = (x0 + 4 + k * 6 + dx, y0 + 4 + dy);
                    if x < w && y < h {
                        img.put_pixel(x, y, c);
                    }
                }
            }
        }
    }
    let mut out = vec![];
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
        .map_err(|e| crate::Error::Invalid(e.to_string()))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::regions::{Artboard, EditBox, build_regions};

    fn r(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect { x, y, width, height }
    }

    /// A document's layers with one shape per rect on a layer, over a full-size background.
    fn layers(shapes: &[Rect], frame: &Rect) -> Vec<Value> {
        let mut kids: Vec<Value> = shapes
            .iter()
            .enumerate()
            .map(|(i, s)| json!({"id": i + 10, "kind": "Ellipse", "fill": "#f5c518", "bounds": {"x": s.x, "y": s.y, "width": s.width, "height": s.height}}))
            .collect();
        kids.push(json!({"id": 2, "kind": "Rectangle", "bounds": {"x": frame.x, "y": frame.y, "width": frame.width, "height": frame.height}}));
        vec![
            json!({"kind": "Layer", "name": "Layer 1", "children": kids}),
            json!({"kind": "Layer", "name": "@ai-edit", "children": [{"id": 99, "kind": "Rectangle", "bounds": {"x": 0, "y": 0, "width": 50, "height": 50}}]}),
        ]
    }

    fn no_regions(w: u32, h: u32) -> EditRegions {
        build_regions(&Artboard { index: 0, name: "A".into(), rect: r(0.0, 0.0, 1.0, 1.0) }, &[], w, h, "p", "")
    }

    #[test]
    fn shapes_in_the_corners_and_centre_get_boxes_there_y_first() {
        let frame = r(100.0, 50.0, 400.0, 200.0);
        // Top left, top right, bottom left, bottom right, centre: offset by the frame's origin.
        let shapes = [
            r(110.0, 55.0, 40.0, 20.0),
            r(450.0, 55.0, 40.0, 20.0),
            r(110.0, 225.0, 40.0, 20.0),
            r(450.0, 225.0, 40.0, 20.0),
            r(280.0, 140.0, 40.0, 20.0),
        ];
        let els = elements(&no_regions(800, 400), &layers(&shapes, &frame), &frame, 800, 400);
        assert_eq!(els.len(), 5, "the background and the @ai-edit box are not elements: {els:?}");
        let words: Vec<&str> = els.iter().map(|e| place_words(&e.bbox)).collect();
        for w in ["top left", "top right", "bottom left", "bottom right", "centre"] {
            assert!(words.contains(&w), "{w} in {words:?}");
        }
        // Axis order: the top-right shape is near the top (small y_min) and far right (big x_max).
        let tr = els.iter().find(|e| place_words(&e.bbox) == "top right").unwrap();
        assert!(tr.bbox[0] < 100 && tr.bbox[3] > 950, "[y_min, x_min, y_max, x_max]: {:?}", tr.bbox);
    }

    #[test]
    fn a_box_holds_the_shape_and_hugs_it() {
        let frame = r(0.0, 0.0, 512.0, 512.0);
        let s = r(96.0, 176.0, 160.0, 160.0);
        let els = elements(&no_regions(1024, 1024), &layers(&[s], &frame), &frame, 1024, 1024);
        let b = els[0].bbox;
        let want = [s.y / 512.0 * 1000.0, s.x / 512.0 * 1000.0, (s.y + s.height) / 512.0 * 1000.0, (s.x + s.width) / 512.0 * 1000.0];
        assert!(
            f64::from(b[0]) <= want[0] && f64::from(b[1]) <= want[1] && f64::from(b[2]) >= want[2] && f64::from(b[3]) >= want[3],
            "{b:?} holds {want:?}"
        );
        for (got, want) in b.iter().zip(want) {
            assert!((f64::from(*got) - want).abs() <= 3.0, "{b:?} within 3 of {want:?}");
        }
    }

    #[test]
    fn the_export_scale_changes_no_box() {
        let frame = r(0.0, 0.0, 300.0, 200.0);
        let shapes = [r(30.0, 40.0, 90.0, 50.0), r(200.0, 120.0, 60.0, 60.0)];
        let at = |s: u32| elements(&no_regions(300 * s, 200 * s), &layers(&shapes, &frame), &frame, 300 * s, 200 * s);
        let one: Vec<GridBox> = at(1).iter().map(|e| e.bbox).collect();
        for s in [2, 3, 4] {
            let other: Vec<GridBox> = at(s).iter().map(|e| e.bbox).collect();
            for (a, b) in one.iter().zip(&other) {
                assert!(a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 4), "scale {s}: {a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn a_crop_frame_shifts_the_boxes_into_its_own_grid() {
        // Per area: the frame is a part of the artboard; a shape at its top left is at the top left
        // of the grid even though it is in the artboard's middle.
        let frame = r(200.0, 200.0, 100.0, 100.0);
        let els = elements(&no_regions(256, 256), &layers(&[r(205.0, 205.0, 20.0, 20.0), r(600.0, 600.0, 20.0, 20.0)], &frame), &frame, 256, 256);
        assert_eq!(els.len(), 1, "a shape outside the frame is left out");
        assert_eq!(place_words(&els[0].bbox), "top left");
        assert!(els[0].bbox[0] <= 50 && els[0].bbox[2] >= 250 && els[0].bbox[2] <= 260, "{:?}", els[0].bbox);
    }

    #[test]
    fn edit_areas_come_first_with_their_pixel_boxes() {
        let ab = Artboard { index: 0, name: "A".into(), rect: r(0.0, 0.0, 200.0, 100.0) };
        let b = EditBox { id: 1, comment: "a kite".into(), rect: r(150.0, 10.0, 40.0, 30.0) };
        let regions = build_regions(&ab, &[(&b, b.rect)], 400, 200, "p", "");
        let els = elements(&regions, &layers(&[r(10.0, 50.0, 40.0, 40.0), r(155.0, 12.0, 30.0, 20.0)], &ab.rect), &ab.rect, 400, 200);
        assert_eq!(els.len(), 2, "the shape inside the edit area is the area's, not kept: {els:?}");
        assert_eq!(els[0].id, "e1");
        assert!(matches!(&els[0].kind, Kind::Edit { instruction } if instruction == "a kite"));
        assert_eq!(els[0].bbox, [100, 750, 400, 950]);
        assert_eq!(place_words(&els[0].bbox), "top right");
    }

    #[test]
    fn the_models_boxes_are_dropped_and_the_keys_are_in_ideograms_order() {
        let els = vec![
            Element { id: "e1".into(), kind: Kind::Edit { instruction: "a red kite".into() }, bbox: [100, 600, 400, 900], px: [0; 4] },
            Element {
                id: "e2".into(),
                kind: Kind::Kept { kind: "Ellipse".into(), fill: Some("#F5C518".into()) },
                bbox: [500, 100, 800, 300],
                px: [0; 4],
            },
        ];
        let model = json!({
            "style_description": {"color_palette": ["#abcdef", "red", "#123"], "medium": "illustration", "aesthetics": "flat", "lighting": "even", "photo": "50mm"},
            "high_level_description": "A sky with a kite.",
            "background": "A pale blue sky.",
            "elements": {"e1": {"desc": "A red kite.", "bbox": [0, 0, 1000, 1000]}, "e9": "nothing"},
            "compositional_deconstruction": {"elements": [{"bbox": [1, 2, 3, 4]}]}
        });
        let c = assemble(Some(&model), &els, "add a kite");
        let order = [
            "high_level_description",
            "style_description",
            "aesthetics",
            "lighting",
            "medium",
            "art_style",
            "color_palette",
            "compositional_deconstruction",
            "background",
            "elements",
        ];
        let at: Vec<usize> = order.iter().map(|k| c.find(&format!("\"{k}\"")).unwrap_or_else(|| panic!("{k} in {c}"))).collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "keys in order: {c}");
        assert!(!c.contains("\"photo\""), "an illustration has art_style, not photo: {c}");
        let v: Value = serde_json::from_str(&c).unwrap();
        let el = &v["compositional_deconstruction"]["elements"];
        assert_eq!(el[0]["bbox"], json!([100, 600, 400, 900]), "our box, not the model's");
        assert_eq!(el[0]["desc"], "A red kite.");
        assert_eq!(
            el[1]["desc"], "The ellipse filled #F5C518 at the left of the image, exactly as it is in image 1.",
            "a kept object: what VectorCraft knows of it"
        );
        assert_eq!(v["style_description"]["color_palette"], json!(["#ABCDEF"]));
        let keys: Vec<&str> = c.match_indices("\"type\"").map(|_| "t").collect();
        assert_eq!(keys.len(), 2);
        assert!(c.find("\"type\"").unwrap() < c.find("\"bbox\"").unwrap() && c.find("\"bbox\"").unwrap() < c.find("\"desc\"").unwrap());
    }

    #[test]
    fn without_the_model_the_caption_is_our_boxes_and_the_request() {
        let els = vec![Element { id: "e1".into(), kind: Kind::Edit { instruction: "a moon".into() }, bbox: [10, 20, 30, 40], px: [0; 4] }];
        let v: Value = serde_json::from_str(&assemble(None, &els, "  a moon ")).unwrap();
        assert_eq!(v["high_level_description"], "a moon");
        assert_eq!(v["compositional_deconstruction"]["elements"][0], json!({"type": "obj", "bbox": [10, 20, 30, 40], "desc": "a moon"}));
    }

    #[test]
    fn random_boxes_round_trip_through_the_grid() {
        // A small deterministic generator: no new dependency.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % u64::from(n)) as u32
        };
        for _ in 0..2000 {
            let (w, h) = (64 + next(2000), 64 + next(2000));
            let (x0, y0) = (next(w - 1), next(h - 1));
            let (x1, y1) = (x0 + 1 + next(w - x0), y0 + 1 + next(h - y0));
            let b = grid_box([x0, y0, x1.min(w), y1.min(h)], w, h);
            assert!(b[0] < b[2] && b[1] < b[3] && b[2] <= 1000 && b[3] <= 1000, "{b:?}");
            // Back to pixels, the box holds the original and is at most a grid step larger.
            let px = |g: u16, size: u32| f64::from(g) / 1000.0 * f64::from(size);
            assert!(px(b[1], w) <= f64::from(x0) + 1e-6 && px(b[3], w) >= f64::from(x1.min(w)) - 1e-6, "{b:?} {x0} {x1} {w}");
            assert!(px(b[0], h) <= f64::from(y0) + 1e-6 && px(b[2], h) >= f64::from(y1.min(h)) - 1e-6, "{b:?} {y0} {y1} {h}");
            let step = |size: u32| f64::from(size) / 1000.0 + 1.0;
            assert!(f64::from(x0) - px(b[1], w) <= step(w) && px(b[2], h) - f64::from(y1.min(h)) <= step(h));
        }
    }

    #[test]
    fn the_overlay_draws_each_box() {
        use image::ImageEncoder as _;
        let img = RgbaImage::from_pixel(100, 50, Rgba([255, 255, 255, 255]));
        let mut png = vec![];
        image::codecs::png::PngEncoder::new(&mut png).write_image(img.as_raw(), 100, 50, image::ExtendedColorType::Rgba8).unwrap();
        let els = vec![Element {
            id: "e1".into(),
            kind: Kind::Edit { instruction: "x".into() },
            bbox: grid_box([10, 10, 60, 40], 100, 50),
            px: [10, 10, 60, 40],
        }];
        let out = image::load_from_memory(&overlay(&png, &els).unwrap()).unwrap().to_rgba8();
        assert_eq!(out.get_pixel(10, 25).0, [230, 0, 126, 255], "the left edge");
        assert_eq!(out.get_pixel(30, 25).0, [255, 255, 255, 255], "inside stays");
    }
}
