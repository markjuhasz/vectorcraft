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
            "{url?: \"http://127.0.0.1:8188\" (the ComfyUI server; default: the VECTORCRAFT_COMFYUI_URL environment variable, else ComfyUI's own address), preset?: \"krea_2_turbo\" (default; see comfyui.presets) | {workflow: {…ComfyUI workflow in API format}, base_image_node: {node, input}, mask_image_node?, region_prompt_node?, region_prompt_format?: \"json\"|\"text\", global_prompt_node?, fold_regions_into_global?: true, sampler_node?, sampler_overrides?: {}, randomize_seed?: true, output_node, export_scale?: 2, mask_feather?: 0, description?} (a preset of your own, keys as the ComfyUI bridge's config.yaml), prompt?: string (the style prompt; empty or left out: the text after @ai-edit in the edit layer's name), artboards?: [i…] (0-based; default every artboard an edit box overlaps), feather?: number (mask feather in pixels; default the preset's), scale?: number (render pixels per point; default the preset's), seed?: integer (default random when the preset randomizes), trace?: false (Image Trace the result and expand it into paths), tracePreset?: string (imageTrace.makeAndExpand's preset), timeout?: 600 (seconds to wait for ComfyUI, per artboard)} edit the areas marked on layers named \"@ai-edit…\" with a model in ComfyUI: every leaf object on such a layer is a box over its bounds, its instruction its note (attributes.set note) or else its name. Each artboard a box overlaps is rendered without the edit layers, sent with the mask of its boxes and the prompts through the preset's workflow, and the image that comes back is placed on a new top layer \"ComfyUI Edit [preset] - <artboard>\" filling the artboard, as one undo step. A preset whose workflow still holds REPLACE_ME, or names a node it doesn't have, is refused, and so is a run ComfyUI refuses (a missing model file: its reasons are given). Not in the web build → {artboards: [{index, name, regions, layer, ids, traced?}], preset, seed?}",
            has_doc,
            edit
        ),
        cmd!(
            query "comfyui.presets",
            "ComfyUI Presets",
            [],
            None,
            "{} → {presets: [{name, description, models: [{folder, file}] (what ComfyUI's models folder must hold), exportScale, maskFeather}], default, url (the server a run uses when none is given)}",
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

fn presets(_: &mut Session, _: &Value) -> Result<Value> {
    let list: Vec<Value> = preset::BUILTIN
        .iter()
        .filter_map(|name| {
            let p = preset::builtin(name)?;
            let models: Vec<Value> = preset::builtin_models(name).iter().map(|(folder, file)| json!({ "folder": folder, "file": file })).collect();
            Some(
                json!({ "name": name, "description": p.description, "models": models, "exportScale": p.export_scale, "maskFeather": p.mask_feather }),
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
    rect: Rect,
    png: Vec<u8>,
    mask: Option<Vec<u8>>,
    regions: EditRegions,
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
}

/// What ComfyUI made for each artboard of a run, until the command places it.
pub struct Generated {
    inputs: Inputs,
    results: Vec<Vec<u8>>,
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
                let run = preset::RunInputs {
                    base_image: &base,
                    mask_image: mask.as_deref(),
                    regions_json: &regions_json,
                    combined_prompt: &combined,
                    global_prompt: &self.prompt,
                    seed: self.inputs.seed,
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
            Ok(Generated { inputs: self.inputs.clone(), results })
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (progress, &self.url, &self.preset, &self.prompt, self.timeout);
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

fn prepare(s: &mut Session, p: &Value) -> Result<ComfyRun> {
    let url = vectorcraft_comfy::server_url(text_param(p, "url", EDIT)?).map_err(|e| bad(EDIT, e.to_string()))?;
    let (preset_name, preset) = preset_of(p)?;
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

    let (doc_uid, reverts) = {
        let st = s.doc()?;
        (st.uid, st.reverts)
    };
    let inspect = s.execute("document.inspect", &json!({}))?;
    let layers = regions::edit_layers(&inspect);
    if layers.is_empty() {
        return Err(bad(EDIT, "no layer named @ai-edit: draw rectangles over the areas to change on a layer whose name starts with @ai-edit"));
    }
    let mut boxes = vec![];
    for layer in &layers {
        let mut notes = |id: u64| -> String {
            s.execute("attributes.info", &json!({ "id": id }))
                .ok()
                .and_then(|v| v.get("note").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_default()
        };
        boxes.extend(regions::boxes(layer, &mut notes));
    }
    let prompt = given_prompt.unwrap_or_else(|| layers.iter().map(|l| l.prompt.clone()).find(|p| !p.is_empty()).unwrap_or_default());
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
    let mut jobs = vec![];
    for (ab, hits) in &matched {
        let px = (ab.rect.width * scale).ceil() * (ab.rect.height * scale).ceil();
        if px > MAX_RENDER_PIXELS as f64 {
            return Err(bad(EDIT, format!("artboard {} would render at {px:.0} pixels, more than {MAX_RENDER_PIXELS}: lower `scale`", ab.name)));
        }
        let png = super::fileio::encode(&doc, "png", &json!({ "artboard": ab.index, "scale": scale, "includeArtboardFill": true }))?;
        let (w, h) = vectorcraft_comfy::png_size(&png).map_err(|e| EngineError::Other(e.to_string()))?;
        let regions = regions::build_regions(ab, hits, w, h, &preset_name, &prompt);
        if regions.regions.is_empty() {
            continue;
        }
        let mask = match &preset.mask_image_node {
            Some(_) => Some(vectorcraft_comfy::mask::png(&vectorcraft_comfy::mask::mask(&regions, feather)).map_err(comfy_err)?),
            None => None,
        };
        jobs.push(Job { artboard: ab.index, name: ab.name.clone(), rect: ab.rect, png, mask, regions });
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
    Ok(ComfyRun { inputs, url, preset, prompt, timeout: Duration::from_secs_f64(timeout) })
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
    Ok(json!({ "artboards": artboards, "preset": g.inputs.preset_name, "seed": g.inputs.seed }))
}

fn place_all(s: &mut Session, g: &Generated) -> Result<Vec<Value>> {
    let mut out = vec![];
    for (job, png) in g.inputs.jobs.iter().zip(&g.results) {
        let Rect { x, y, width, height } = job.rect;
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
            // Place keeps the image's aspect inside rect: pin it to the artboard exactly.
            s.execute("select.set", &json!({ "ids": ids }))?;
            s.execute("object.setBounds", &json!({ "x": x, "y": y, "width": width, "height": height, "reference": 0 }))?;
        }
        let mut entry = json!({ "index": job.artboard, "name": job.name, "regions": job.regions.regions.len(), "layer": layer, "ids": ids });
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
    Ok(out)
}
