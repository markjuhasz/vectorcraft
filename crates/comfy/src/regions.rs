//! Edit boxes → per-artboard pixel regions.
//!
//! Coordinates are VectorCraft's page space as `document.inspect` gives them: points, x right,
//! y down. A box is any leaf object on an `@ai-edit` layer, by its bounds; its instruction is its
//! note (Attributes panel) or else its name.

use serde::Serialize;
use serde_json::Value;

/// The prefix that marks a layer of edit boxes (any case).
pub const EDIT_LAYER_PREFIX: &str = "@ai-edit";

/// An axis-aligned box in points.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    fn x1(&self) -> f64 {
        self.x + self.width
    }
    fn y1(&self) -> f64 {
        self.y + self.height
    }

    /// The overlap of two boxes; `None` when they only touch or are apart.
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let (x0, y0) = (self.x.max(o.x), self.y.max(o.y));
        let (x1, y1) = (self.x1().min(o.x1()), self.y1().min(o.y1()));
        (x1 > x0 && y1 > y0).then_some(Rect { x: x0, y: y0, width: x1 - x0, height: y1 - y0 })
    }

    /// `{x, y, width, height}` with finite numbers and a positive size.
    pub(crate) fn from_json(v: &Value) -> Option<Rect> {
        let n = |k: &str| v.get(k).and_then(Value::as_f64).filter(|f| f.is_finite());
        let r = Rect { x: n("x")?, y: n("y")?, width: n("width")?, height: n("height")? };
        (r.width > 0.0 && r.height > 0.0).then_some(r)
    }
}

/// An artboard: its index in the document, its name and its box.
#[derive(Clone, Debug, PartialEq)]
pub struct Artboard {
    pub index: usize,
    pub name: String,
    pub rect: Rect,
}

/// One box on an edit layer: the object's id, its instruction and its bounds.
#[derive(Clone, Debug, PartialEq)]
pub struct EditBox {
    pub id: u64,
    pub comment: String,
    pub rect: Rect,
}

/// An edit layer: its id, whether it shows, the style prompt its name carries and the ids of the
/// objects that may be boxes.
#[derive(Clone, Debug, PartialEq)]
pub struct EditLayer {
    pub id: u64,
    pub visible: bool,
    pub prompt: String,
    /// `(id, name, bounds)` of each leaf object in it, at any depth.
    pub leaves: Vec<(u64, String, Option<Rect>)>,
}

/// The artboards of `document.inspect`'s result, by index.
pub fn artboards(inspect: &Value) -> Vec<Artboard> {
    let list = inspect.get("artboards").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    list.iter()
        .enumerate()
        .filter_map(|(index, a)| {
            let name =
                a.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).map_or_else(|| format!("Artboard {}", index + 1), str::to_string);
            Some(Artboard { index, name, rect: Rect::from_json(a)? })
        })
        .collect()
}

/// `@ai-edit`, `@ai-edit: neon poster`, `@ai-edit - neon poster` or `@ai-edit neon poster` → the
/// style text after the prefix.
pub fn prompt_from_layer_name(name: &str) -> String {
    let rest = if starts_with_prefix(name) { name.get(EDIT_LAYER_PREFIX.len()..).unwrap_or("") } else { "" };
    rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '-' | '–' | '—' | '|')).trim().to_string()
}

fn starts_with_prefix(name: &str) -> bool {
    name.get(..EDIT_LAYER_PREFIX.len()).is_some_and(|p| p.eq_ignore_ascii_case(EDIT_LAYER_PREFIX))
}

pub(crate) fn children(n: &Value) -> &[Value] {
    n.get("children").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn is_container(n: &Value) -> bool {
    matches!(n.get("kind").and_then(Value::as_str), Some("Layer" | "Group" | "Clip Group"))
}

fn id_of(n: &Value) -> Option<u64> {
    n.get("id").and_then(Value::as_u64)
}

/// Every layer or sublayer of `document.inspect`'s tree whose name starts with `@ai-edit`.
pub fn edit_layers(inspect: &Value) -> Vec<EditLayer> {
    fn walk(nodes: &[Value], out: &mut Vec<EditLayer>) {
        for n in nodes {
            let name = n.get("name").and_then(Value::as_str).unwrap_or("");
            if n.get("kind").and_then(Value::as_str) == Some("Layer")
                && starts_with_prefix(name)
                && let Some(id) = id_of(n)
            {
                let mut leaves = vec![];
                collect_leaves(children(n), &mut leaves);
                let visible = n.get("visible").and_then(Value::as_bool).unwrap_or(true);
                out.push(EditLayer { id, visible, prompt: prompt_from_layer_name(name), leaves });
            }
            walk(children(n), out);
        }
    }
    fn collect_leaves(nodes: &[Value], out: &mut Vec<(u64, String, Option<Rect>)>) {
        for n in nodes {
            if is_container(n) {
                collect_leaves(children(n), out);
            } else if let Some(id) = id_of(n) {
                let name = n.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                out.push((id, name, n.get("bounds").and_then(Rect::from_json)));
            }
        }
    }
    let mut out = vec![];
    walk(inspect.get("layers").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default(), &mut out);
    out
}

/// `document.inspect` names an unnamed object by its kind in angle brackets, such as `<Rectangle>`.
fn unnamed(name: &str) -> bool {
    name.is_empty() || (name.starts_with('<') && name.ends_with('>'))
}

/// The boxes of `layer`: each leaf with a size, its instruction its note (from `note_of`) when it
/// has one, else its name. One with neither still edits its area, guided by the style prompt.
pub fn boxes(layer: &EditLayer, note_of: &mut dyn FnMut(u64) -> String) -> Vec<EditBox> {
    layer
        .leaves
        .iter()
        .filter_map(|(id, name, rect)| {
            let rect = (*rect)?;
            let note = note_of(*id).trim().to_string();
            let comment = if !note.is_empty() || unnamed(name) { note } else { name.trim().to_string() };
            Some(EditBox { id: *id, comment, rect })
        })
        .collect()
}

/// For each artboard the boxes overlap, in artboard order: the artboard and each box clipped to it.
/// A box over two artboards edits both, each with its own part.
pub fn match_boxes<'a>(boxes: &'a [EditBox], artboards: &'a [Artboard]) -> Vec<(&'a Artboard, Vec<(&'a EditBox, Rect)>)> {
    artboards
        .iter()
        .filter_map(|ab| {
            let hits: Vec<_> = boxes.iter().filter_map(|b| Some((b, b.rect.intersect(&ab.rect)?))).collect();
            (!hits.is_empty()).then_some((ab, hits))
        })
        .collect()
}

/// A clipped box → `[x0, y0, x1, y1]` pixels of the artboard's render of `px_w` × `px_h`. The
/// corners round outwards, so a box never loses its edge pixels.
pub fn to_pixels(clipped: &Rect, artboard: &Rect, px_w: u32, px_h: u32) -> [u32; 4] {
    let (sx, sy) = (f64::from(px_w) / artboard.width, f64::from(px_h) / artboard.height);
    let local = |v: f64, o: f64, size: f64| (v - o).clamp(0.0, size);
    let lx0 = local(clipped.x, artboard.x, artboard.width);
    let ly0 = local(clipped.y, artboard.y, artboard.height);
    let lx1 = local(clipped.x1(), artboard.x, artboard.width);
    let ly1 = local(clipped.y1(), artboard.y, artboard.height);
    let px = |v: f64, max: u32| v.clamp(0.0, f64::from(max)) as u32;
    [px((lx0 * sx + 1e-9).floor(), px_w), px((ly0 * sy + 1e-9).floor(), px_h), px((lx1 * sx - 1e-9).ceil(), px_w), px((ly1 * sy - 1e-9).ceil(), px_h)]
}

/// One region of an artboard's render.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Region {
    pub id: String,
    pub comment: String,
    /// `[x0, y0, x1, y1]` in pixels.
    pub bbox_xyxy: [u32; 4],
    /// `[x, y, width, height]` in pixels.
    pub bbox_xywh: [u32; 4],
    /// `bbox_xyxy` divided by the render's size, to four decimals.
    pub bbox_norm: [f64; 4],
}

/// What one artboard's edit sends: its regions in its render's pixels and the prompts. Serialized,
/// it is the region JSON a region-prompt node takes.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EditRegions {
    pub artboard_id: String,
    pub artboard_name: String,
    pub model_preset: String,
    pub resolution: Resolution,
    pub global_prompt: String,
    pub regions: Vec<Region>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}

/// The regions of `artboard`'s render of `px_w` × `px_h` from its clipped boxes; a box less than a
/// pixel across is left out.
pub fn build_regions(artboard: &Artboard, matched: &[(&EditBox, Rect)], px_w: u32, px_h: u32, preset: &str, global_prompt: &str) -> EditRegions {
    let norm = |v: u32, size: u32| (f64::from(v) / f64::from(size.max(1)) * 10_000.0).round() / 10_000.0;
    let regions = matched
        .iter()
        .map(|(b, clipped)| (b, to_pixels(clipped, &artboard.rect, px_w, px_h)))
        .filter(|(_, [x0, y0, x1, y1])| x1 > x0 && y1 > y0)
        .enumerate()
        .map(|(n, (b, [x0, y0, x1, y1]))| Region {
            id: format!("region_{}", n + 1),
            comment: b.comment.clone(),
            bbox_xyxy: [x0, y0, x1, y1],
            bbox_xywh: [x0, y0, x1 - x0, y1 - y0],
            bbox_norm: [norm(x0, px_w), norm(y0, px_h), norm(x1, px_w), norm(y1, px_h)],
        })
        .collect();
    EditRegions {
        artboard_id: format!("ab_{}", artboard.index + 1),
        artboard_name: artboard.name.clone(),
        model_preset: preset.to_string(),
        resolution: Resolution { width: px_w, height: px_h },
        global_prompt: global_prompt.to_string(),
        regions,
    }
}

/// Where a region lies in its image, in words: "top left", "center", "bottom right"…
fn place_words(r: &Region) -> &'static str {
    let [x0, y0, x1, y1] = r.bbox_norm;
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let col = if cx < 1.0 / 3.0 {
        0
    } else if cx > 2.0 / 3.0 {
        2
    } else {
        1
    };
    let row = if cy < 1.0 / 3.0 {
        0
    } else if cy > 2.0 / 3.0 {
        2
    } else {
        1
    };
    [["top left", "top center", "top right"], ["center left", "center", "center right"], ["bottom left", "bottom center", "bottom right"]][row][col]
}

/// One text prompt for models without per-region prompting: each region's instruction (with where
/// it is when there are several), then the style.
/// The request for a captioner: each comment with where its area is in words, even a single one
/// (a captioner that isn't told places what it adds anywhere), then the style prompt.
pub fn located_prompt(r: &EditRegions) -> String {
    let mut parts: Vec<String> =
        r.regions.iter().filter(|g| !g.comment.is_empty()).map(|g| format!("In the {} area: {}", place_words(g), g.comment)).collect();
    if !r.global_prompt.is_empty() {
        parts.push(r.global_prompt.clone());
    }
    parts.join("\n")
}

pub fn combined_prompt(r: &EditRegions) -> String {
    let asks: Vec<&Region> = r.regions.iter().filter(|g| !g.comment.is_empty()).collect();
    let mut parts: Vec<String> = match asks.as_slice() {
        [one] => vec![one.comment.clone()],
        many => many.iter().map(|g| format!("In the {} area: {}", place_words(g), g.comment)).collect(),
    };
    if !r.global_prompt.is_empty() {
        parts.push(r.global_prompt.clone());
    }
    parts.join("\n")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn r(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect { x, y, width, height }
    }

    #[test]
    fn layer_names_give_the_style_prompt() {
        assert_eq!(prompt_from_layer_name("@AI-Edit: neon poster"), "neon poster");
        assert_eq!(prompt_from_layer_name("@ai-edit — flat"), "flat");
        assert_eq!(prompt_from_layer_name("@ai-edit"), "");
        assert_eq!(prompt_from_layer_name("Layer 1"), "");
    }

    #[test]
    fn a_box_over_two_artboards_edits_each_part() {
        let abs = vec![
            Artboard { index: 0, name: "A".into(), rect: r(0.0, 0.0, 100.0, 100.0) },
            Artboard { index: 1, name: "B".into(), rect: r(120.0, 0.0, 100.0, 100.0) },
        ];
        let boxes = vec![EditBox { id: 7, comment: "sky".into(), rect: r(80.0, 10.0, 60.0, 20.0) }];
        let m = match_boxes(&boxes, &abs);
        assert_eq!(m.len(), 2);
        let (_, first) = &m[0];
        let (_, second) = &m[1];
        assert!(first[0].1.x1() <= 100.0 && second[0].1.x >= 120.0, "each part stays on its artboard");
    }

    #[test]
    fn pixel_boxes_round_outwards_and_stay_in_the_image() {
        let ab = r(10.0, 10.0, 100.0, 50.0);
        let [x0, y0, x1, y1] = to_pixels(&r(20.3, 9.0, 200.0, 10.2), &ab, 200, 100);
        assert!(x0 <= 21 && y0 == 0, "the left edge rounds down and clamps");
        assert!(x1 == 200 && y1 >= 19, "the right edge clamps to the image and the bottom rounds up");
    }

    #[test]
    fn notes_win_over_names_and_kind_names_are_not_instructions() {
        let inspect = json!({"layers": [{"id": 1, "kind": "Layer", "name": "@ai-edit: ink", "children": [
            {"id": 2, "kind": "Path", "name": "<Rectangle>", "bounds": {"x": 0, "y": 0, "width": 5, "height": 5}},
            {"id": 3, "kind": "Group", "name": "g", "children": [
                {"id": 4, "kind": "Path", "name": "make it red", "bounds": {"x": 0, "y": 0, "width": 5, "height": 5}}]},
            {"id": 5, "kind": "Path", "name": "named", "bounds": {"x": 0, "y": 0, "width": 5, "height": 5}}]}]});
        let layers = edit_layers(&inspect);
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].prompt, "ink");
        let b = boxes(&layers[0], &mut |id| if id == 5 { "from the note".into() } else { String::new() });
        let comments: Vec<_> = b.iter().map(|b| b.comment.as_str()).collect();
        assert_eq!(comments, ["", "make it red", "from the note"]);
    }
}
