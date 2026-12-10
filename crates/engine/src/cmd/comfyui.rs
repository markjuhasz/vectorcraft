//! ComfyUI region edit (`comfyui.*`): areas of the artboards, marked with shapes on a layer named
//! `@ai-edit…`, sent through a model in a ComfyUI server, and the edited art placed back over each
//! artboard on a new layer.
//!
//! The user draws shapes on an `@ai-edit` layer (its name after the prefix is the style prompt),
//! each with its instruction in its note (Attributes) or its name. `comfyui.edit` renders each
//! artboard a shape overlaps with the edit layers hidden, makes the mask of the boxes, runs the
//! preset's workflow in ComfyUI for each artboard, and places each result on a new top layer
//! filling its artboard, optionally traced into paths, as one undo step. Pixels outside the boxes
//! come back unchanged with the built-in Krea 2 Turbo preset.
//!
//! Like Image Trace ([`super::TraceRun`]), the work splits so the app can run it off the UI
//! thread: [`ComfyRun::prepare`] reads the document, [`ComfyRun::run`] talks to ComfyUI without
//! it, and [`Generated::hand_in`] gives what came back to the command, which places it instead of
//! running ComfyUI again. The control channel, MCP and scripts run the command at once. The web
//! build has no ComfyUI client: the command says so.
//!
//! The geometry, presets and HTTP client are `vectorcraft-comfy`'s.

use std::time::Duration;

use serde_json::{Map, Value, json};
use vectorcraft_comfy::preset::{self, Preset};
use vectorcraft_comfy::regions::{self, EditRegions, Rect};
use vectorcraft_doc::NodeId;

use super::{CommandSpec, EngineError, Result, Session, always, bad, cmd, has_doc, number_or, switch_or, text_param};

/// The built-in presets, the default first, and the names they are shown by.
pub use vectorcraft_comfy::caption::release as release_captioner;
pub use vectorcraft_comfy::preset::{BUILTIN as PRESETS, DEFAULT_PRESET, builtin_label as preset_label};

const EDIT: &str = "comfyui.edit";

/// The longest a run may wait for ComfyUI by default, per artboard.
pub const DEFAULT_TIMEOUT_SECS: f64 = 600.0;

/// The most artboards one run edits.
pub const MAX_ARTBOARDS: usize = 64;

/// The most pixels a render sent to ComfyUI may have.
pub const MAX_RENDER_PIXELS: u64 = 64 * 1024 * 1024;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "comfyui.edit",
            "ComfyUI Region Edit…",
            ["Object"],
            None,
            "{url?: \"http://127.0.0.1:8188\" (the ComfyUI server; default: the VECTORCRAFT_COMFYUI_URL environment variable, else ComfyUI's own address), preset?: \"krea_2_turbo\" (default) | \"ideogram_4_6\" (see comfyui.presets) | {workflow: {…ComfyUI workflow in API format}, base_image_node: {node, input}, mask_image_node?, region_prompt_node?, region_prompt_format?: \"json\"|\"text\", global_prompt_node?, fold_regions_into_global?: true, sampler_node?, sampler_overrides?: {}, randomize_seed?: true, seed_input?: \"seed\" (the sampler's seed input; noise_seed for RandomNoise), comfy_url? (this preset's server when the run names none), output_node, export_scale?: 2, mask_feather?: 0, description?} (a preset of your own, keys as the ComfyUI bridge's config.yaml), prompt?: string (the style prompt; empty or left out: the text after @ai-edit in the edit layer's name), artboards?: [i…] (0-based; default every artboard an edit box overlaps), feather?: number (mask feather in pixels; default the preset's), scale?: number (render pixels per point; default the preset's), seed?: integer (default random when the preset randomizes), mode?: \"whole\" (default: one generation per artboard with every box in it) | \"areas\" (one generation per box, of the box with context round it), regions?: [{rect: [x, y, width, height], text}] (the areas to edit, instead of the @ai-edit boxes), style?: id | [id…] (style presets, see comfyui.stylePresets: their phrase for the model is added to the prompt), references?: [object id | {id, name?} | {path, name?} | {dataBase64, name?}…] (reference images, in order, image 2 onwards (image 1 is the artwork): an object is rendered alone; `name` says what it is for the captioner; at most 6:1; Ideogram 4.6 takes up to 4, Krea 2 Turbo none), expansion?: \"off\" (default) | \"local\" | \"magic\" (Ideogram 4.6 only: expand the request into Ideogram's JSON caption first; local: a local OpenAI-style chat server writes it in seconds, from the request and the render, and is asked to release its model after, whatever happens; if it fails, the caption still has VectorCraft's boxes and your instructions, and captionWarning says why; magic: the in-graph Magic Prompt node, about 10 minutes on a laptop), captioner?: {url, model, freeComfy?: true (ask ComfyUI to free its memory first)} (for local), captionFormat?: \"edit\" (default: Ideogram's instruction caption, its guide's caption for an edit: the changes, what stays, places in words, quoted text kept exactly, image 1 the artwork and images 2… the references) | \"layout\" (its text-to-image caption of the edited image, every element's bbox [y_min, x_min, y_max, x_max] on the 0–1000 grid computed by VectorCraft; not the guide's caption for an edit), boxesOverlay?: folder (save each image sent and the same with its boxes drawn on it, <artboard>_sent.png and <artboard>_boxes.png), caption?: string (an Ideogram caption to run as it is, such as one a run wrote and the user edited), magicPrompt?: bool (as expansion \"magic\"), trace?: false (Image Trace the result and expand it into paths), tracePreset?: string (imageTrace.makeAndExpand's preset), timeout?: 600 (seconds to wait for ComfyUI, per artboard)} edit the areas marked on layers named \"@ai-edit…\" with a model in ComfyUI: every leaf object on such a layer is a box over its bounds, its instruction its note (attributes.set note) or else its name. Each artboard a box overlaps is rendered without the edit layers, sent with the mask of its boxes and the prompts through the preset's workflow, and the image is rendered on white where the artboard is clear, and what comes back is placed on a new top layer \"ComfyUI Edit [preset] - <artboard>\" over the edited areas only (cropped to them, the feathered mask as its alpha, and clear where the result differs from the render by no more than a small colour drift), as one undo step. A preset whose workflow still holds REPLACE_ME, or names a node it doesn't have, is refused, and so is a run ComfyUI refuses (a missing model file: its reasons are given). Not in the web build → {artboards: [{index, name, regions, layer, ids, traced?, caption? (the caption it ran with)}], preset, seed?, captionWarning?}",
            has_doc,
            edit
        ),
        cmd!(
            "comfyui.comment",
            "Add AI Edit Comment",
            [],
            None,
            "{text: string (what this area should become; at most 2000 characters), rect?: [x, y, width, height] (default: the bounds of the selected objects)} mark an area for comfyui.edit: an unfilled magenta box, 1 pt stroke, over rect on the topmost layer named \"@ai-edit…\", created on top (not printing) when there is none, with the text as its note and its name. The current layer and the selection stay as they were. One undo step → {id, layer, text, rect}",
            has_doc,
            comment
        ),
        cmd!(
            query "comfyui.comments",
            "AI Edit Comments",
            [],
            None,
            "{} the boxes on layers named \"@ai-edit…\" that comfyui.edit sends, topmost layer first → {comments: [{id, layer, text (its note, else its name), rect: [x, y, width, height]}], prompt (the style prompt the first such layer's name carries)}",
            has_doc,
            comments
        ),
        cmd!(
            "comfyui.editSelection",
            "AI Edit Selection",
            [],
            None,
            "{prompt: string (what the selected area should become), padding?: 8 (points round the selection's bounds), mode?, preset?, style?, references?, expansion?, captioner?, captionFormat?, boxesOverlay?, caption?, magicPrompt?, seed?, scale?, feather?, trace?, tracePreset?, url?, timeout? (as comfyui.edit)} comfyui.edit of one area: the selected objects' bounds, padded, with prompt as its instruction; no comment box is made → as comfyui.edit",
            has_doc,
            edit_selection
        ),
        cmd!(
            query "comfyui.stylePresets",
            "AI Edit Style Presets",
            [],
            None,
            "{model?: \"krea_2_turbo\"|\"ideogram_4_6\"} the style presets comfyui.edit's `style` takes → {styles: [{id, label, prompt (the phrase for model, else the shared one)}]}",
            always,
            style_presets_cmd
        ),
        cmd!(
            query "comfyui.presets",
            "ComfyUI Presets",
            [],
            None,
            "{} → {presets: [{name, label, description, models: [{folder, file}] (what ComfyUI's models folder must hold), exportScale, maskFeather}], default, url (the server a run uses when none is given)}",
            always,
            presets
        ),
        cmd!(
            query "comfyui.status",
            "ComfyUI Status",
            [],
            None,
            "{url?} is the ComfyUI server reachable? → {url, reachable, version?, error?}; never fails for an unreachable server. Not in the web build",
            always,
            status
        ),
    ]
}

fn comfy_err(e: vectorcraft_comfy::Error) -> EngineError {
    match e {
        vectorcraft_comfy::Error::Cancelled => EngineError::Cancelled,
        vectorcraft_comfy::Error::Invalid(m) | vectorcraft_comfy::Error::Preset(m) => bad(EDIT, m),
        e => EngineError::Other(e.to_string()),
    }
}

/// The ComfyUI server a run uses when none is named.
pub fn default_url() -> String {
    vectorcraft_comfy::server_url(None).unwrap_or_else(|_| vectorcraft_comfy::DEFAULT_URL.to_string())
}

const COMMENT: &str = "comfyui.comment";

/// The most characters a comment keeps.
pub const MAX_COMMENT_CHARS: usize = 2000;

/// The note of object `id`, or empty.
fn note_of(s: &mut Session, id: u64) -> String {
    s.execute("attributes.info", &json!({ "id": id }))
        .ok()
        .and_then(|v| v.get("note").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}

fn comments(s: &mut Session, _: &Value) -> Result<Value> {
    let inspect = s.execute("document.inspect", &json!({}))?;
    let layers = regions::edit_layers(&inspect);
    let mut out = vec![];
    for layer in &layers {
        let mut notes = |id: u64| note_of(s, id);
        for b in regions::boxes(layer, &mut notes) {
            let Rect { x, y, width, height } = b.rect;
            out.push(json!({ "id": b.id, "layer": layer.id, "text": b.comment, "rect": [x, y, width, height] }));
        }
    }
    let prompt = layers.iter().map(|l| l.prompt.clone()).find(|p| !p.is_empty()).unwrap_or_default();
    Ok(json!({ "comments": out, "prompt": prompt }))
}

/// The rect `p` gives, else the union of the selected objects' bounds.
fn comment_rect(s: &mut Session, p: &Value) -> Result<Rect> {
    if let Some(v) = p.get("rect").filter(|v| !v.is_null()) {
        let n: Vec<f64> = v.as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        return match n.as_slice() {
            [x, y, w, h] if n.iter().all(|f| f.is_finite()) && *w > 0.0 && *h > 0.0 => Ok(Rect { x: *x, y: *y, width: *w, height: *h }),
            _ => Err(bad(COMMENT, "`rect` must be [x, y, width, height] with a positive width and height")),
        };
    }
    let selected: Vec<u64> = {
        let st = s.doc()?;
        st.selection.in_paint_order(&st.doc).into_iter().map(|id| id.0).collect()
    };
    if selected.is_empty() {
        return Err(bad(COMMENT, "select the objects to comment on, or give `rect`"));
    }
    let inspect = s.execute("document.inspect", &json!({}))?;
    let mut found: Option<(f64, f64, f64, f64)> = None;
    let mut stack: Vec<&Value> = inspect.get("layers").and_then(Value::as_array).into_iter().flatten().collect();
    while let Some(n) = stack.pop() {
        stack.extend(n.get("children").and_then(Value::as_array).into_iter().flatten());
        if n.get("id").and_then(Value::as_u64).is_none_or(|id| !selected.contains(&id)) {
            continue;
        }
        let b = n.get("bounds");
        let f = |k: &str| b.and_then(|b| b.get(k)).and_then(Value::as_f64).filter(|v| v.is_finite());
        let (Some(x), Some(y), Some(w), Some(h)) = (f("x"), f("y"), f("width"), f("height")) else { continue };
        found = Some(match found {
            None => (x, y, x + w, y + h),
            Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x + w), y1.max(y + h)),
        });
    }
    match found {
        Some((x0, y0, x1, y1)) if x1 > x0 && y1 > y0 => Ok(Rect { x: x0, y: y0, width: x1 - x0, height: y1 - y0 }),
        _ => Err(bad(COMMENT, "the selection has no area to comment on: give `rect`")),
    }
}

fn comment(s: &mut Session, p: &Value) -> Result<Value> {
    let text = text_param(p, "text", COMMENT)?.map(str::trim).unwrap_or("");
    if text.is_empty() {
        return Err(bad(COMMENT, "missing `text`: what should this area become?"));
    }
    if text.chars().count() > MAX_COMMENT_CHARS {
        return Err(bad(COMMENT, format!("`text` is longer than {MAX_COMMENT_CHARS} characters")));
    }
    let text = text.to_string();
    let rect = comment_rect(s, p)?;
    let own_group = s.active().is_some_and(|st| st.undo_group.is_none());
    if own_group {
        s.begin_named_undo_group(Some("Add AI Edit Comment".into()));
    }
    let r = add_comment(s, &text, rect);
    if own_group {
        s.end_undo_group(r.is_err());
    }
    r
}

fn add_comment(s: &mut Session, text: &str, rect: Rect) -> Result<Value> {
    let (current, selection): (Option<u64>, Vec<u64>) = {
        let st = s.doc()?;
        (st.current_layer().map(|l| l.0), st.selection.in_paint_order(&st.doc).into_iter().map(|id| id.0).collect())
    };
    let inspect = s.execute("document.inspect", &json!({}))?;
    let layer = match regions::edit_layers(&inspect).first() {
        Some(l) => {
            s.execute("layer.setCurrent", &json!({ "id": l.id }))?;
            l.id
        }
        None => {
            let made = s.execute("layer.new", &json!({ "name": regions::EDIT_LAYER_PREFIX, "top": true, "printable": false }))?;
            made.get("id").and_then(Value::as_u64).ok_or_else(|| EngineError::Other("layer.new named no layer".into()))?
        }
    };
    let Rect { x, y, width, height } = rect;
    let made = s.execute("shape.rectangle", &json!({ "x": x, "y": y, "width": width, "height": height }))?;
    let id = made.get("id").and_then(Value::as_u64).ok_or_else(|| EngineError::Other("shape.rectangle named no object".into()))?;
    s.execute("paint.setFill", &json!({ "ids": [id], "none": true }))?;
    s.execute("paint.setStroke", &json!({ "ids": [id], "color": "#ff00ff" }))?;
    s.execute("stroke.set", &json!({ "ids": [id], "weight": 1 }))?;
    s.execute("attributes.set", &json!({ "id": id, "note": text }))?;
    let name: String = text.chars().take(120).collect();
    s.execute("object.setProps", &json!({ "id": id, "name": name }))?;
    // The user's layer and selection, as they were.
    if let Some(l) = current.filter(|l| *l != layer) {
        s.execute("layer.setCurrent", &json!({ "id": l }))?;
    }
    s.execute("select.set", &json!({ "ids": selection }))?;
    Ok(json!({ "id": id, "layer": layer, "text": text, "rect": [x, y, width, height] }))
}

/// The style presets `style` takes: each one's id and label.
pub fn style_presets() -> Vec<(String, String)> {
    vectorcraft_comfy::styles::styles().into_iter().map(|st| (st.id, st.label)).collect()
}

fn style_presets_cmd(_: &mut Session, p: &Value) -> Result<Value> {
    let model = text_param(p, "model", "comfyui.stylePresets")?.unwrap_or(preset::DEFAULT_PRESET);
    let styles: Vec<Value> =
        vectorcraft_comfy::styles::styles().iter().map(|st| json!({ "id": st.id, "label": st.label, "prompt": st.prompt_for(model) })).collect();
    Ok(json!({ "styles": styles }))
}

/// The params of `comfyui.edit` that edit the selection's area with `p`'s prompt.
pub fn selection_edit_params(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "comfyui.editSelection";
    let prompt = text_param(p, "prompt", C)?
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| bad(C, "missing `prompt`: what should the selected area become?"))?;
    let padding = number_or(p, "padding", 8.0, C)?;
    if !(padding.is_finite() && (0.0..=1000.0).contains(&padding)) {
        return Err(bad(C, "`padding` must be 0 to 1000 points"));
    }
    let r = comment_rect(s, &json!({})).map_err(|_| bad(C, "select the artwork to edit"))?;
    let mut q = p.as_object().cloned().unwrap_or_default();
    q.remove("prompt");
    q.remove("padding");
    q.insert(
        "regions".into(),
        json!([{ "rect": [r.x - padding, r.y - padding, r.width + 2.0 * padding, r.height + 2.0 * padding], "text": prompt }]),
    );
    Ok(Value::Object(q))
}

fn edit_selection(s: &mut Session, p: &Value) -> Result<Value> {
    let q = selection_edit_params(s, p)?;
    s.execute(EDIT, &q)
}

fn presets(_: &mut Session, _: &Value) -> Result<Value> {
    let list: Vec<Value> = preset::BUILTIN
        .iter()
        .filter_map(|name| {
            let p = preset::builtin(name)?;
            let models: Vec<Value> = preset::builtin_models(name).iter().map(|(folder, file)| json!({ "folder": folder, "file": file })).collect();
            Some(
                json!({ "name": name, "label": preset::builtin_label(name), "description": p.description, "models": models, "exportScale": p.export_scale, "maskFeather": p.mask_feather }),
            )
        })
        .collect();
    Ok(json!({ "presets": list, "default": preset::DEFAULT_PRESET, "url": default_url() }))
}

fn status(_: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "comfyui.status";
    let url = vectorcraft_comfy::server_url(text_param(p, "url", C)?).map_err(|e| bad(C, e.to_string()))?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        Ok(match vectorcraft_comfy::client::Client::new(&url).system_stats() {
            Ok(stats) => json!({ "url": url, "reachable": true, "version": stats["system"]["comfyui_version"] }),
            Err(e) => json!({ "url": url, "reachable": false, "error": e.to_string() }),
        })
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = url;
        Err(EngineError::Other(NO_CLIENT.into()))
    }
}

#[cfg(target_arch = "wasm32")]
const NO_CLIENT: &str = "the web build can't connect to ComfyUI: use the desktop app";

/// One artboard of a run: where it is, its render, its mask and its regions.
#[derive(Clone)]
struct Job {
    artboard: usize,
    name: String,
    png: Vec<u8>,
    /// The mask PNG sent, when the preset takes one.
    mask: Option<Vec<u8>>,
    /// The feathered mask at the render's size (one byte a pixel): the placed result's alpha.
    alpha: Vec<u8>,
    size: (u32, u32),
    /// What is placed: the edited boxes, padded for the feather, as a page rect and the render's
    /// pixels `[x0, y0, x1, y1]`.
    place: (Rect, [u32; 4]),
    regions: EditRegions,
    /// The render's elements with their boxes on Ideogram's grid, for a layout caption.
    elements: Vec<vectorcraft_comfy::layout::Element>,
}

/// How a run generates: one image per artboard with every box in it, or one per box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Whole,
    Areas,
}

fn mode_param(p: &Value) -> Result<Mode> {
    match text_param(p, "mode", EDIT)? {
        None | Some("whole") => Ok(Mode::Whole),
        Some("areas") => Ok(Mode::Areas),
        Some(_) => Err(bad(EDIT, "`mode` must be \"whole\" (one image per artboard) or \"areas\" (one per box)")),
    }
}

/// The area rendered round box `clip` in per-area mode: the box with as much around it again on
/// each side (at least 64 pt), for context, inside the artboard.
fn context_frame(ab: &regions::Artboard, clip: &Rect) -> Rect {
    let pad = (clip.width.max(clip.height) / 2.0).max(64.0);
    let x0 = (clip.x - pad).max(ab.rect.x);
    let y0 = (clip.y - pad).max(ab.rect.y);
    let x1 = (clip.x + clip.width + pad).min(ab.rect.x + ab.rect.width);
    let y1 = (clip.y + clip.height + pad).min(ab.rect.y + ab.rect.height);
    Rect { x: x0, y: y0, width: (x1 - x0).max(1.0), height: (y1 - y0).max(1.0) }
}

/// The union of `regions`' pixel boxes, padded by `pad` pixels, inside `w` × `h`.
fn place_box(regions: &EditRegions, pad: u32, w: u32, h: u32) -> Option<[u32; 4]> {
    let mut it = regions.regions.iter().map(|r| r.bbox_xyxy);
    let first = it.next()?;
    let [x0, y0, x1, y1] = it.fold(first, |a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
    Some([x0.saturating_sub(pad), y0.saturating_sub(pad), (x1 + pad).min(w), (y1 + pad).min(h)])
}

/// What a run is doing, for its progress: which artboard (from 1) of how many, and its stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub artboard: usize,
    pub of: usize,
    pub stage: Stage,
}

/// A run's stage for one artboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Asking ComfyUI to free its memory for the captioner.
    FreeingComfy,
    /// The local captioner is writing the caption, for this many seconds.
    Captioning(u64),
    Uploading,
    /// Queued or running in ComfyUI, for this many seconds.
    Running(u64),
    Downloading,
}

/// What both halves of a run share: where it was made and with what.
#[derive(Clone)]
struct Inputs {
    doc: u64,
    reverts: u64,
    params: Value,
    preset_name: String,
    seed: Option<u64>,
    trace: bool,
    trace_preset: Option<String>,
    jobs: Vec<Job>,
}

/// A region edit made away from its command ([`ComfyRun::prepare`], [`ComfyRun::run`]).
pub struct ComfyRun {
    inputs: Inputs,
    url: String,
    preset: Preset,
    prompt: String,
    timeout: Duration,
    /// The reference images, as PNG (or the bytes of an image file), in order.
    references: Vec<Vec<u8>>,
    /// What each reference is, in order.
    reference_names: Vec<String>,
    magic_prompt: Option<bool>,
    expansion: Expansion,
    /// A caption to use as it is (one the user edited), instead of writing one.
    caption: Option<String>,
}

/// How the prompt is expanded before the run.
#[derive(Clone, Debug, PartialEq)]
pub enum Expansion {
    Off,
    /// A local chat server writes Ideogram's JSON caption from the request and the render.
    Local(vectorcraft_comfy::caption::Captioner, vectorcraft_comfy::caption::Format),
    /// Ideogram 4.6's Magic Prompt node, in the graph (slow on a laptop).
    Magic,
}

/// `expansion` (\"off\" | \"local\" | \"magic\", with `captioner` for local), or the older
/// `magicPrompt: true`.
fn expansion_param(p: &Value, preset: &Preset) -> Result<Expansion> {
    let magic = match p.get("magicPrompt") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(bad(EDIT, "`magicPrompt` must be true or false")),
    };
    let named = text_param(p, "expansion", EDIT)?;
    let e = match (named, magic) {
        (Some("magic"), _) | (None, true) => Expansion::Magic,
        (None | Some("off"), false) => Expansion::Off,
        (Some("off"), true) => return Err(bad(EDIT, "`magicPrompt: true` and `expansion: \"off\"` disagree")),
        (Some("local"), _) => {
            let c = p.get("captioner").and_then(Value::as_object).ok_or_else(|| {
                bad(
                    EDIT,
                    "`expansion: \"local\"` needs `captioner: {url, model, freeComfy?}`: set the local captioner up in Preferences › AI Integrations",
                )
            })?;
            let field = |k: &str| c.get(k).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
            let url = field("url").ok_or_else(|| bad(EDIT, "`captioner.url` is missing: the captioner's server address"))?;
            let model = field("model").ok_or_else(|| bad(EDIT, "`captioner.model` is missing: the model id the server runs"))?;
            let free_comfy = c.get("freeComfy").and_then(Value::as_bool).unwrap_or(true);
            let format = match text_param(p, "captionFormat", EDIT)? {
                None | Some("edit") => vectorcraft_comfy::caption::Format::Edit,
                Some("layout") => vectorcraft_comfy::caption::Format::Layout,
                Some(_) => {
                    return Err(bad(
                        EDIT,
                        "`captionFormat` must be \"edit\" (Ideogram's instruction caption) or \"layout\" (its text-to-image caption, with boxes)",
                    ));
                }
            };
            Expansion::Local(vectorcraft_comfy::caption::Captioner { url, model, free_comfy }, format)
        }
        (Some(_), _) => return Err(bad(EDIT, "`expansion` must be \"off\", \"local\" or \"magic\"")),
    };
    match &e {
        Expansion::Magic if preset.magic_prompt_node.is_none() => {
            Err(bad(EDIT, "this model has no Magic Prompt (magicPrompt): only Ideogram 4.6 has"))
        }
        Expansion::Local(..) if preset.magic_prompt_node.is_none() => {
            Err(bad(EDIT, "the local captioner writes Ideogram 4.6's JSON caption: this model takes a plain prompt, so use expansion \"off\""))
        }
        _ => Ok(e),
    }
}

/// What ComfyUI made for each artboard of a run, until the command places it.
pub struct Generated {
    inputs: Inputs,
    results: Vec<Vec<u8>>,
    /// The caption each job ran with, when one was written or given.
    captions: Vec<Option<String>>,
    /// Why the captioner's caption wasn't used, when it failed and the plain prompt ran instead.
    caption_warning: Option<String>,
}

impl Generated {
    /// Hand it to the next `comfyui.edit` with the same params in the document it was made in,
    /// which places it instead of running ComfyUI again ([`ComfyRun::params`]).
    pub fn hand_in(self, s: &mut Session) {
        s.comfy_hand_off = Some(self);
    }
}

impl ComfyRun {
    /// The run `comfyui.edit` with `p` makes in the active document: its boxes found, its
    /// artboards rendered and its masks made, checked as the command checks them.
    pub fn prepare(s: &mut Session, p: &Value) -> Result<ComfyRun> {
        prepare(s, p)
    }

    /// The params of the command that places this run's results.
    pub fn params(&self) -> &Value {
        &self.inputs.params
    }

    /// The local captioner's address, when the run has one write its caption.
    pub fn captioner_url(&self) -> Option<String> {
        match (&self.expansion, &self.caption) {
            (Expansion::Local(c, _), None) => Some(c.url.clone()),
            _ => None,
        }
    }

    /// How many artboards it edits.
    pub fn artboards(&self) -> usize {
        self.inputs.jobs.len()
    }

    /// The document it was prepared in ([`crate::DocState::uid`]).
    pub fn doc(&self) -> u64 {
        self.inputs.doc
    }

    /// Has File › Revert replaced the content of the document it was prepared in since then?
    pub fn reverted(&self, s: &Session) -> bool {
        s.documents().iter().any(|st| st.uid == self.inputs.doc && st.reverts != self.inputs.reverts)
    }

    /// Sends each artboard through ComfyUI, telling `progress` how far it has got → what came
    /// back, or why it failed or stopped ([`EngineError::Cancelled`] once `progress` answers
    /// `false`). It touches no document, so it can run on any thread.
    pub fn run(&self, progress: &(dyn Fn(Progress) -> bool + Sync)) -> Result<Generated> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use vectorcraft_comfy::client::{self, Client};
            let c = Client::new(&self.url);
            let of = self.inputs.jobs.len();
            let mut results = Vec::with_capacity(of);
            let mut captions = Vec::with_capacity(of);
            let mut caption_warning = None;
            if !self.references.is_empty() && !progress(Progress { artboard: 1, of, stage: Stage::Uploading }) {
                return Err(EngineError::Cancelled);
            }
            let mut references = vec![];
            for (i, bytes) in self.references.iter().enumerate() {
                references.push(c.upload_image(bytes, &format!("vc_ref_{}.png", i + 1)).map_err(comfy_err)?);
            }
            for (n, job) in self.inputs.jobs.iter().enumerate() {
                let at = |stage| Progress { artboard: n + 1, of, stage };
                if !progress(at(Stage::Uploading)) {
                    return Err(EngineError::Cancelled);
                }
                let id = job.regions.artboard_id.as_str();
                let base = c.upload_image(&job.png, &format!("vc_{id}.png")).map_err(comfy_err)?;
                let mask = match (&job.mask, &self.preset.mask_image_node) {
                    (Some(m), Some(_)) => Some(c.upload_image(m, &format!("vc_mask_{id}.png")).map_err(comfy_err)?),
                    _ => None,
                };
                let regions_json = serde_json::to_string(&job.regions).map_err(|e| EngineError::Other(e.to_string()))?;
                let combined = regions::combined_prompt(&job.regions);
                let caption = match (&self.caption, &self.expansion) {
                    (Some(c), _) => Some(c.clone()),
                    (None, Expansion::Local(cap, format)) => {
                        let refs: Vec<String> = self.references.iter().map(|r| vectorcraft_format::base64_encode(r)).collect();
                        let stage = |st: vectorcraft_comfy::caption::Stage| match st {
                            vectorcraft_comfy::caption::Stage::FreeingComfy => progress(at(Stage::FreeingComfy)),
                            vectorcraft_comfy::caption::Stage::Writing(secs) => progress(at(Stage::Captioning(secs))),
                            vectorcraft_comfy::caption::Stage::Releasing => true,
                        };
                        let instruction = regions::located_prompt(&job.regions);
                        let render = vectorcraft_format::base64_encode(&job.png);
                        let req = vectorcraft_comfy::caption::Request {
                            instruction: &instruction,
                            render_b64: &render,
                            references_b64: &refs,
                            reference_names: &self.reference_names,
                            elements: &job.elements,
                            format: *format,
                        };
                        match cap.caption(&self.url, &req, &stage) {
                            Ok(c) => Some(c),
                            Err(vectorcraft_comfy::Error::Cancelled) => return Err(EngineError::Cancelled),
                            Err(e) => {
                                // The caption still has our boxes and the instructions, without the model's words.
                                caption_warning = Some(format!("the local captioner failed, so the caption has only your instructions: {e}"));
                                Some(vectorcraft_comfy::caption::assemble(&req, None))
                            }
                        }
                    }
                    _ => None,
                };
                if !progress(at(Stage::Uploading)) {
                    return Err(EngineError::Cancelled);
                }
                let (combined, global) = match &caption {
                    Some(c) => (c.clone(), String::new()),
                    // Ideogram's guide: an edit says what stays as well as what changes.
                    None if self.preset.magic_prompt_node.is_some() => {
                        (format!("{combined}\nEverything else in image 1 stays the same."), self.prompt.clone())
                    }
                    None => (combined, self.prompt.clone()),
                };
                captions.push(caption);
                let run = preset::RunInputs {
                    base_image: &base,
                    mask_image: mask.as_deref(),
                    regions_json: &regions_json,
                    combined_prompt: &combined,
                    global_prompt: &global,
                    seed: self.inputs.seed,
                    references: &references,
                    magic_prompt: self.magic_prompt,
                };
                let wf = preset::patch_workflow(&self.preset, &run).map_err(comfy_err)?;
                let prompt_id = c.queue(&wf).map_err(comfy_err)?;
                let stage = |s: client::Stage| match s {
                    client::Stage::Running(secs) => progress(at(Stage::Running(secs))),
                    client::Stage::Uploading => progress(at(Stage::Uploading)),
                    client::Stage::Downloading => progress(at(Stage::Downloading)),
                };
                let images = c.wait(&prompt_id, &self.preset.output_node, self.timeout, Duration::from_millis(400), &stage).map_err(comfy_err)?;
                if !progress(at(Stage::Downloading)) {
                    return Err(EngineError::Cancelled);
                }
                let first = images.first().ok_or_else(|| EngineError::Other("ComfyUI made no image".into()))?;
                let bytes = c.view(first).map_err(comfy_err)?;
                vectorcraft_comfy::png_size(&bytes)
                    .map_err(|_| EngineError::Other(format!("ComfyUI's result for {} is not a PNG image", job.name)))?;
                results.push(bytes);
            }
            Ok(Generated { inputs: self.inputs.clone(), results, captions, caption_warning })
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ =
                (progress, &self.url, &self.preset, &self.prompt, self.timeout, &self.references, self.magic_prompt, &self.expansion, &self.caption);
            Err(EngineError::Other(NO_CLIENT.into()))
        }
    }
}

/// The preset `p` names, by name or given whole → its name and the preset.
fn preset_of(p: &Value) -> Result<(String, Preset)> {
    match p.get("preset") {
        None | Some(Value::Null) => {
            let name = preset::DEFAULT_PRESET;
            Ok((name.to_string(), preset::builtin(name).ok_or_else(|| EngineError::Other("the built-in preset can't be read".into()))?))
        }
        Some(Value::String(name)) => {
            let p = preset::builtin(name).ok_or_else(|| bad(EDIT, format!("no preset `{name}`; presets: {}", preset::BUILTIN.join(", "))))?;
            Ok((name.clone(), p))
        }
        Some(v @ Value::Object(_)) => Ok(("custom".into(), Preset::from_json(v).map_err(comfy_err)?)),
        Some(_) => Err(bad(EDIT, "`preset` must be a preset's name or a preset object")),
    }
}

fn artboards_param(p: &Value) -> Result<Option<Vec<usize>>> {
    match p.get("artboards") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| {
                v.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| bad(EDIT, "`artboards` must be a list of 0-based artboard indexes"))
            })
            .collect::<Result<Vec<_>>>()
            .map(Some),
        Some(_) => Err(bad(EDIT, "`artboards` must be a list of 0-based artboard indexes")),
    }
}

/// The phrase of the style presets `style` names (an id or a list of ids) for `model`.
fn style_param(p: &Value, model: &str) -> Result<String> {
    let ids: Vec<String> = match p.get("style") {
        None | Some(Value::Null) => return Ok(String::new()),
        Some(Value::String(id)) if id.trim().is_empty() => return Ok(String::new()),
        Some(Value::String(id)) => vec![id.clone()],
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().map(str::to_string).ok_or_else(|| bad(EDIT, "`style` must be a style preset id or a list of them")))
            .collect::<Result<_>>()?,
        Some(_) => return Err(bad(EDIT, "`style` must be a style preset id or a list of them")),
    };
    vectorcraft_comfy::styles::phrase(&ids, model).map_err(comfy_err)
}

/// The areas `regions` gives instead of the `@ai-edit` boxes: `[{rect: [x, y, width, height], text}]`.
fn regions_param(p: &Value) -> Result<Option<Vec<regions::EditBox>>> {
    let list = match p.get("regions") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(a)) if !a.is_empty() => a,
        Some(_) => return Err(bad(EDIT, "`regions` must be a non-empty list of {rect: [x, y, width, height], text}")),
    };
    list.iter()
        .map(|r| {
            let n: Vec<f64> = r.get("rect").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
            let text = r.get("text").and_then(Value::as_str).unwrap_or("").trim().chars().take(MAX_COMMENT_CHARS).collect();
            match n.as_slice() {
                [x, y, w, h] if n.iter().all(|f| f.is_finite()) && *w > 0.0 && *h > 0.0 => {
                    Ok(regions::EditBox { id: 0, comment: text, rect: Rect { x: *x, y: *y, width: *w, height: *h } })
                }
                _ => Err(bad(EDIT, "each region needs `rect`: [x, y, width, height] with a positive size")),
            }
        })
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

/// The most bytes one reference image may have.
const MAX_REFERENCE_BYTES: usize = 64 * 1024 * 1024;

/// The reference images `references` names, in order: an object id (rendered to PNG alone), `{id}`,
/// `{path}` (an image file) or `{dataBase64}` (an image's bytes).
/// The longest side of an image Ideogram takes, as a multiple of its shortest (its guide: 6:1).
const MAX_ASPECT: f64 = 6.0;

/// Does a `w` × `h` image keep within [`MAX_ASPECT`]?
fn aspect_ok(w: u32, h: u32) -> bool {
    let (a, b) = (f64::from(w.max(h)), f64::from(w.min(h).max(1)));
    a / b <= MAX_ASPECT
}

/// The reference images `references` names, in order, each with what it is (for the captioner's
/// "image 2 is…"): an object rendered alone, a file or image data, and the `name` given with it.
fn reference_images(s: &mut Session, p: &Value, preset: &Preset) -> Result<Vec<(Vec<u8>, String)>> {
    let list = match p.get("references") {
        None | Some(Value::Null) => return Ok(vec![]),
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return Err(bad(EDIT, "`references` must be a list of object ids, {path} or {dataBase64}")),
    };
    if list.is_empty() {
        return Ok(vec![]);
    }
    if preset.reference_inputs.is_empty() || preset.max_references == 0 {
        return Err(bad(EDIT, "this model takes no reference images: remove them, or choose Ideogram 4.6"));
    }
    if list.len() > preset.max_references {
        return Err(bad(EDIT, format!("this model takes at most {} reference images", preset.max_references)));
    }
    let mut out = vec![];
    for r in &list {
        let id = r.as_u64().or_else(|| r.get("id").and_then(Value::as_u64));
        let given = r.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
        let name = if let Some(id) = id {
            let kind = s.doc().ok().and_then(|st| st.doc.node(NodeId(id)).map(|n| n.kind_label().to_lowercase()));
            format!("the {} #{id} from the document, alone", kind.unwrap_or_else(|| "artwork".into()))
        } else if let Some(path) = r.get("path").and_then(Value::as_str) {
            format!(
                "the image file {}",
                std::path::Path::new(path).file_name().map_or_else(|| path.to_string(), |f| f.to_string_lossy().into_owned())
            )
        } else {
            "an image".to_string()
        };
        let name = given.unwrap_or(name);
        let bytes = if let Some(id) = id {
            render_object(s, id)?
        } else if let Some(path) = r.get("path").and_then(Value::as_str) {
            crate::file_access::check_read(path).map_err(|e| bad(EDIT, e))?;
            let meta = std::fs::metadata(path).map_err(|e| bad(EDIT, format!("{path}: {e}")))?;
            if meta.len() > MAX_REFERENCE_BYTES as u64 {
                return Err(bad(EDIT, format!("{path} is larger than 64 MiB")));
            }
            std::fs::read(path).map_err(|e| bad(EDIT, format!("{path}: {e}")))?
        } else if let Some(data) = r.get("dataBase64").and_then(Value::as_str) {
            vectorcraft_format::base64_decode(data).ok_or_else(|| bad(EDIT, "a reference's `dataBase64` is not valid base64"))?
        } else {
            return Err(bad(EDIT, "each reference is an object id, {id}, {path} or {dataBase64}"));
        };
        if bytes.is_empty() || bytes.len() > MAX_REFERENCE_BYTES {
            return Err(bad(EDIT, "a reference image is empty or larger than 64 MiB"));
        }
        let size = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().ok().and_then(|r| r.into_dimensions().ok());
        match size {
            None => return Err(bad(EDIT, format!("{name} is not an image VectorCraft can read"))),
            Some((w, h)) if !aspect_ok(w, h) => return Err(bad(EDIT, format!("{name} is {w} × {h}: Ideogram takes images up to 6:1"))),
            Some(_) => {}
        }
        out.push((bytes, name));
    }
    Ok(out)
}

/// Object `id` rendered alone to PNG, at about 1024 pixels on its longer side. The selection is
/// put back as it was.
fn render_object(s: &mut Session, id: u64) -> Result<Vec<u8>> {
    if s.doc()?.doc.node(NodeId(id)).is_none() {
        return Err(bad(EDIT, format!("no object {id} to use as a reference")));
    }
    let selection: Vec<u64> = {
        let st = s.doc()?;
        st.selection.in_paint_order(&st.doc).into_iter().map(|i| i.0).collect()
    };
    s.execute("select.set", &json!({ "ids": [id] }))?;
    let info = s.execute("document.inspect", &json!({}));
    let size = info.ok().and_then(|v| bounds_of(&v, id)).map_or(512.0, |(w, h)| w.max(h)).max(1.0);
    let scale = (1024.0 / size).clamp(0.25, 8.0);
    let r = s.execute("document.export", &json!({ "format": "png", "selectedOnly": true, "useArtboards": false, "scale": scale }));
    s.execute("select.set", &json!({ "ids": selection }))?;
    let data = r?
        .get("dataBase64")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| EngineError::Other("the reference render made no image".into()))?;
    vectorcraft_format::base64_decode(&data).ok_or_else(|| EngineError::Other("the reference render is not valid base64".into()))
}

/// The width and height of object `id` in `document.inspect`'s tree.
fn bounds_of(inspect: &Value, id: u64) -> Option<(f64, f64)> {
    let mut stack: Vec<&Value> = inspect.get("layers").and_then(Value::as_array).into_iter().flatten().collect();
    while let Some(n) = stack.pop() {
        if n.get("id").and_then(Value::as_u64) == Some(id) {
            let b = n.get("bounds")?;
            return Some((b.get("width")?.as_f64()?, b.get("height")?.as_f64()?));
        }
        stack.extend(n.get("children").and_then(Value::as_array).into_iter().flatten());
    }
    None
}

fn prepare(s: &mut Session, p: &Value) -> Result<ComfyRun> {
    let (preset_name, preset) = preset_of(p)?;
    let given_url = text_param(p, "url", EDIT)?.filter(|u| !u.trim().is_empty()).or(preset.comfy_url.as_deref());
    let url = vectorcraft_comfy::server_url(given_url).map_err(|e| bad(EDIT, e.to_string()))?;
    let scale = number_or(p, "scale", preset.export_scale, EDIT)?;
    if !(scale.is_finite() && scale > 0.0 && scale <= 16.0) {
        return Err(bad(EDIT, "`scale` must be more than 0 and at most 16 pixels per point"));
    }
    let feather = number_or(p, "feather", preset.mask_feather, EDIT)?;
    if !(feather.is_finite() && (0.0..=vectorcraft_comfy::mask::MAX_FEATHER).contains(&feather)) {
        return Err(bad(EDIT, format!("`feather` must be 0 to {} pixels", vectorcraft_comfy::mask::MAX_FEATHER)));
    }
    let timeout = number_or(p, "timeout", DEFAULT_TIMEOUT_SECS, EDIT)?;
    if !(timeout.is_finite() && (1.0..=86_400.0).contains(&timeout)) {
        return Err(bad(EDIT, "`timeout` must be 1 to 86400 seconds"));
    }
    let seed = match p.get("seed") {
        None | Some(Value::Null) => preset.randomize_seed.then(vectorcraft_comfy::random_seed),
        Some(v) => Some(v.as_u64().ok_or_else(|| bad(EDIT, "`seed` must be a whole number of 0 or more"))?),
    };
    let trace = switch_or(p, "trace", false, EDIT)?;
    let trace_preset = text_param(p, "tracePreset", EDIT)?.map(str::to_string);
    let wanted = artboards_param(p)?;
    let given_prompt = text_param(p, "prompt", EDIT)?.map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    let style = style_param(p, &preset_name)?;
    let expansion = expansion_param(p, &preset)?;
    let magic_prompt = match (&expansion, preset.magic_prompt_node.is_some()) {
        (Expansion::Magic, _) => Some(true),
        (_, true) => Some(false),
        (_, false) => None,
    };
    let caption = text_param(p, "caption", EDIT)?.map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    if caption.is_some() && preset.magic_prompt_node.is_none() && preset_name != "custom" {
        return Err(bad(EDIT, "`caption` is an Ideogram 4.6 caption: this model takes a plain prompt"));
    }
    let given_regions = regions_param(p)?;

    let (doc_uid, reverts) = {
        let st = s.doc()?;
        (st.uid, st.reverts)
    };
    let (references, reference_names): (Vec<Vec<u8>>, Vec<String>) = reference_images(s, p, &preset)?.into_iter().unzip();
    let inspect = s.execute("document.inspect", &json!({}))?;
    let layers = regions::edit_layers(&inspect);
    if layers.is_empty() && given_regions.is_none() {
        return Err(bad(EDIT, "no layer named @ai-edit: draw rectangles over the areas to change on a layer whose name starts with @ai-edit"));
    }
    let mut boxes = given_regions.clone().unwrap_or_default();
    for layer in layers.iter().filter(|_| given_regions.is_none()) {
        let mut notes = |id: u64| -> String {
            s.execute("attributes.info", &json!({ "id": id }))
                .ok()
                .and_then(|v| v.get("note").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_default()
        };
        boxes.extend(regions::boxes(layer, &mut notes));
    }
    let prompt = given_prompt.unwrap_or_else(|| layers.iter().map(|l| l.prompt.clone()).find(|p| !p.is_empty()).unwrap_or_default());
    let prompt = [prompt, style].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ");
    let mut artboards = regions::artboards(&inspect);
    if let Some(w) = &wanted {
        if let Some(missing) = w.iter().find(|i| **i >= artboards.len()) {
            return Err(bad(EDIT, format!("no artboard {missing}: the document has {}", artboards.len())));
        }
        artboards.retain(|a| w.contains(&a.index));
    }
    let matched = regions::match_boxes(&boxes, &artboards);
    if matched.is_empty() {
        return Err(bad(EDIT, format!("none of the {} edit box(es) on the @ai-edit layers overlaps an artboard to edit", boxes.len())));
    }
    if matched.len() > MAX_ARTBOARDS {
        return Err(bad(EDIT, format!("at most {MAX_ARTBOARDS} artboards at once: choose some with `artboards`")));
    }

    // The renders leave the edit layers out, as if hidden, without changing the document.
    let mut doc = vectorcraft_doc::Document::clone(&s.doc()?.doc);
    for layer in &layers {
        if let Some(n) = doc.node_mut(NodeId(layer.id)) {
            n.visible = false;
        }
    }
    let mode = mode_param(p)?;
    // Where to save each render and its boxes drawn on it, to check them by eye.
    let overlay_dir = text_param(p, "boxesOverlay", EDIT)?.map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    let mut jobs = vec![];
    for (ab, hits) in &matched {
        // Whole image: the artboard with every box in it. Per area: each box with context round it.
        let frames: Vec<(Rect, Vec<(&regions::EditBox, Rect)>)> = match mode {
            Mode::Whole => vec![(ab.rect, hits.clone())],
            Mode::Areas => hits.iter().map(|(b, clip)| (context_frame(ab, clip), vec![(*b, *clip)])).collect(),
        };
        for (k, (frame, hits)) in frames.into_iter().enumerate() {
            let px = (frame.width * scale).ceil() * (frame.height * scale).ceil();
            if px > MAX_RENDER_PIXELS as f64 {
                return Err(bad(EDIT, format!("artboard {} would render at {px:.0} pixels, more than {MAX_RENDER_PIXELS}: lower `scale`", ab.name)));
            }
            // Flattened onto white where the artboard is clear: ComfyUI drops alpha, and clear
            // pixels would come back black.
            let render = match mode {
                Mode::Whole => json!({ "artboard": ab.index, "scale": scale, "includeArtboardFill": true, "background": "white" }),
                Mode::Areas => {
                    json!({ "rect": [frame.x, frame.y, frame.width, frame.height], "scale": scale, "includeArtboardFill": true, "background": "white" })
                }
            };
            let png = super::fileio::encode(&doc, "png", &render)?;
            let (w, h) = vectorcraft_comfy::png_size(&png).map_err(|e| EngineError::Other(e.to_string()))?;
            if preset.magic_prompt_node.is_some() && !aspect_ok(w, h) {
                return Err(bad(
                    EDIT,
                    format!("{} is {w} × {h} px: Ideogram edits images up to 6:1; use Per Area, or edit a narrower artboard", ab.name),
                ));
            }
            let framed = regions::Artboard { index: ab.index, name: ab.name.clone(), rect: frame };
            let mut regions = regions::build_regions(&framed, &hits, w, h, &preset_name, &prompt);
            if regions.regions.is_empty() {
                continue;
            }
            if mode == Mode::Areas {
                regions.artboard_id = format!("ab_{}_{}", ab.index + 1, k + 1);
            }
            let alpha_img = vectorcraft_comfy::mask::mask(&regions, feather);
            let mask = match &preset.mask_image_node {
                Some(_) => Some(vectorcraft_comfy::mask::png(&alpha_img).map_err(comfy_err)?),
                None => None,
            };
            let pad = (feather * 2.0).ceil() as u32 + 2;
            let Some(pbox) = place_box(&regions, pad, w, h) else { continue };
            let (sx, sy) = (frame.width / f64::from(w), frame.height / f64::from(h));
            let page = Rect {
                x: frame.x + f64::from(pbox[0]) * sx,
                y: frame.y + f64::from(pbox[1]) * sy,
                width: f64::from(pbox[2] - pbox[0]) * sx,
                height: f64::from(pbox[3] - pbox[1]) * sy,
            };
            let alpha = alpha_img.into_raw();
            let layers = inspect.get("layers").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            let elements = vectorcraft_comfy::layout::elements(&regions, layers, &frame, w, h);
            if let Some(dir) = &overlay_dir {
                let id = &regions.artboard_id;
                let drawn = vectorcraft_comfy::layout::overlay(&png, &elements).map_err(comfy_err)?;
                for (name, bytes) in [(format!("{id}_sent.png"), &png), (format!("{id}_boxes.png"), &drawn)] {
                    let path = std::path::Path::new(dir).join(name);
                    let path = path.to_string_lossy().into_owned();
                    crate::file_access::check_write(&path).map_err(|e| bad(EDIT, e))?;
                    std::fs::write(&path, bytes).map_err(|e| bad(EDIT, format!("can't write {path}: {e}")))?;
                }
            }
            jobs.push(Job { artboard: ab.index, name: ab.name.clone(), png, mask, alpha, size: (w, h), place: (page, pbox), regions, elements });
        }
    }
    if jobs.is_empty() {
        return Err(bad(EDIT, "every edit box is less than a pixel across at this scale"));
    }
    // The command that places the results runs with the same params, the seed fixed.
    let mut params = if p.is_object() { p.clone() } else { json!({}) };
    if let (Some(o), Some(seed)) = (params.as_object_mut(), seed) {
        o.insert("seed".into(), seed.into());
    }
    let inputs = Inputs { doc: doc_uid, reverts, params, preset_name, seed, trace, trace_preset, jobs };
    Ok(ComfyRun {
        inputs,
        url,
        preset,
        prompt,
        timeout: Duration::from_secs_f64(timeout),
        references,
        reference_names,
        magic_prompt,
        expansion,
        caption,
    })
}

fn edit(s: &mut Session, p: &Value) -> Result<Value> {
    let handed = s.comfy_hand_off.take();
    let here = s.doc().map(|st| (st.uid, st.reverts)).ok();
    let generated = match handed {
        Some(g) if here == Some((g.inputs.doc, g.inputs.reverts)) && same_params(&g.inputs.params, p) => g,
        _ => {
            let run = prepare(s, p)?;
            run.run(&|_| true)?
        }
    };
    place(s, generated)
}

/// Are `a` and `b` the same params, keys in any order?
fn same_params(a: &Value, b: &Value) -> bool {
    let norm = |v: &Value| v.as_object().cloned().unwrap_or_else(Map::new);
    norm(a) == norm(b)
}

/// Places each result over its artboard on a new top layer, as one undo step.
fn place(s: &mut Session, g: Generated) -> Result<Value> {
    let own_group = s.active().is_some_and(|st| st.undo_group.is_none());
    if own_group {
        s.begin_named_undo_group(Some("ComfyUI Region Edit".into()));
    }
    let r = place_all(s, &g);
    if own_group {
        s.end_undo_group(r.is_err());
    }
    let artboards = r?;
    let mut out = json!({ "artboards": artboards, "preset": g.inputs.preset_name, "seed": g.inputs.seed });
    if let Some(w) = &g.caption_warning {
        out["captionWarning"] = json!(w);
    }
    Ok(out)
}

/// The edited part of `result`: the job's place box, with the feathered mask as alpha, so only the
/// edited areas cover the artwork and their edges blend.
fn cut_out(job: &Job, result: &[u8]) -> Result<Vec<u8>> {
    use image::ImageEncoder as _;
    let img = image::load_from_memory(result).map_err(|e| EngineError::Other(format!("ComfyUI's result can't be read: {e}")))?.to_rgba8();
    let (w, h) = job.size;
    let img = if img.dimensions() == (w, h) { img } else { image::imageops::resize(&img, w, h, image::imageops::FilterType::Lanczos3) };
    let sent = image::load_from_memory(&job.png).ok().map(|i| i.to_rgba8()).filter(|i| i.dimensions() == (w, h));
    let [x0, y0, x1, y1] = job.place.1;
    let mut out = image::RgbaImage::new(x1.saturating_sub(x0).max(1), y1.saturating_sub(y0).max(1));
    for (ox, oy, px) in out.enumerate_pixels_mut() {
        let (x, y) = (x0 + ox, y0 + oy);
        if x >= w || y >= h {
            continue;
        }
        let mut c = *img.get_pixel(x, y);
        let a = job.alpha.get((y as usize) * (w as usize) + x as usize).copied().unwrap_or(0);
        // Where the result is the render all but a model's small colour drift, the artwork shows
        // through: no faint square of slightly other colour round what changed.
        let keep = sent.as_ref().map_or(255, |s| changed(s.get_pixel(x, y).0, c.0));
        c.0[3] = ((u32::from(c.0[3]) * u32::from(a) * u32::from(keep)) / (255 * 255)) as u8;
        *px = c;
    }
    let mut bytes = vec![];
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(out.as_raw(), out.width(), out.height(), image::ExtendedColorType::Rgba8)
        .map_err(|e| EngineError::Other(e.to_string()))?;
    Ok(bytes)
}

/// How much a result pixel `b` differs from the sent one `a`, as an alpha: 0 for a drift of at most
/// [`DRIFT`] on every channel, 255 from twice that, a ramp between.
pub(crate) fn changed(a: [u8; 4], b: [u8; 4]) -> u8 {
    let d = (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0);
    match d {
        d if d <= DRIFT => 0,
        d if d >= 2 * DRIFT => 255,
        d => ((u32::from(d - DRIFT) * 255) / u32::from(DRIFT)) as u8,
    }
}

/// The colour drift a model leaves on pixels it didn't mean to change, per channel.
const DRIFT: u8 = 10;

fn place_all(s: &mut Session, g: &Generated) -> Result<Vec<Value>> {
    let mut out = vec![];
    for (n, (job, result)) in g.inputs.jobs.iter().zip(&g.results).enumerate() {
        let png = cut_out(job, result)?;
        let png = &png;
        let Rect { x, y, width, height } = job.place.0;
        let layer = format!("ComfyUI Edit [{}] - {}", g.inputs.preset_name, job.name);
        let layer: String = layer.chars().take(200).collect();
        s.execute("layer.new", &json!({ "name": layer, "top": true }))?;
        let placed = s.execute(
            "file.place",
            &json!({
                "name": format!("comfyui_{}.png", job.regions.artboard_id),
                "dataBase64": vectorcraft_format::base64_encode(png),
                "rect": [x, y, width, height],
                "link": false,
                "showImportOptions": false,
            }),
        )?;
        let ids: Vec<u64> = placed.get("ids").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).collect();
        if !ids.is_empty() {
            // Place keeps the image's aspect inside rect: pin it over the edited area exactly.
            s.execute("select.set", &json!({ "ids": ids }))?;
            s.execute("object.setBounds", &json!({ "x": x, "y": y, "width": width, "height": height, "reference": 0 }))?;
        }
        let mut entry = json!({ "index": job.artboard, "name": job.name, "regions": job.regions.regions.len(), "layer": layer, "ids": ids });
        if let Some(Some(c)) = g.captions.get(n) {
            entry["caption"] = json!(c);
        }
        if g.inputs.trace
            && let Some(id) = ids.first()
        {
            let mut tp = json!({ "id": id });
            if let Some(name) = &g.inputs.trace_preset {
                tp["preset"] = json!(name);
            }
            entry["traced"] = s.execute("imageTrace.makeAndExpand", &tp)?;
        }
        out.push(entry);
    }
    // Nothing is left selected: a stray key can't delete what was placed.
    s.execute("select.set", &json!({ "ids": [] }))?;
    Ok(out)
}
