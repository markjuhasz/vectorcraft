//! Model presets: a ComfyUI workflow in API format (ComfyUI: Workflow › Export (API)) and which
//! node inputs a run writes. The keys are those of the Python bridge's `config.yaml`, so a preset
//! made for it works here as it is, with its workflow given inline.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{Error, Result};

/// A value that marks a workflow as not set up for a real model yet.
pub const PLACEHOLDER_MARK: &str = "REPLACE_ME";

/// The built-in preset a run uses when none is named.
pub const DEFAULT_PRESET: &str = "krea_2_turbo";

/// One input of one node: `workflow[node]["inputs"][input]`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NodeRef {
    pub node: String,
    pub input: String,
}

/// A preset. Any mapping left out is not written.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    #[serde(default)]
    pub description: String,
    /// The workflow in API format: node id → `{class_type, inputs}`. Keys starting with `_` are
    /// comments.
    pub workflow: Map<String, Value>,
    /// The `LoadImage` input that takes the artboard's render.
    pub base_image_node: NodeRef,
    /// The input that takes the mask (255 edit, 0 keep).
    #[serde(default)]
    pub mask_image_node: Option<NodeRef>,
    /// The input that takes the regions: as their JSON (`region_prompt_format: "json"`) or as one
    /// combined prompt (`"text"`).
    #[serde(default)]
    pub region_prompt_node: Option<NodeRef>,
    #[serde(default = "json_format")]
    pub region_prompt_format: String,
    /// The input that takes the style prompt; with no region node and `fold_regions_into_global`,
    /// the combined prompt.
    #[serde(default)]
    pub global_prompt_node: Option<NodeRef>,
    #[serde(default = "yes")]
    pub fold_regions_into_global: bool,
    /// The sampler, which gets `sampler_overrides` and the seed.
    #[serde(default)]
    pub sampler_node: Option<String>,
    #[serde(default)]
    pub sampler_overrides: Map<String, Value>,
    #[serde(default = "yes")]
    pub randomize_seed: bool,
    /// The sampler node's seed input: `seed` for KSampler, `noise_seed` for RandomNoise.
    #[serde(default = "seed_name")]
    pub seed_input: String,
    /// This preset's ComfyUI server, used when a run names none.
    #[serde(default)]
    pub comfy_url: Option<String>,
    /// The node whose first image comes back (`SaveImage`).
    pub output_node: String,
    /// Render pixels per point.
    #[serde(default = "two")]
    pub export_scale: f64,
    /// The mask's default feather radius in pixels.
    #[serde(default)]
    pub mask_feather: f64,
    /// Where reference images go: each one is loaded, scaled like the render, and wired to the
    /// next slot of every input listed here, in the order given. Empty: the preset takes none.
    #[serde(default)]
    pub reference_inputs: Vec<ReferenceInput>,
    /// The most reference images the preset takes.
    #[serde(default)]
    pub max_references: usize,
    /// A boolean input that turns the model's prompt rewriter on or off (Ideogram's Magic Prompt).
    #[serde(default)]
    pub magic_prompt_node: Option<NodeRef>,
}

/// A growing image input of a node that takes reference images: `{prefix}{first}`,
/// `{prefix}{first + 1}`, … (`images.image2` for Ideogram46MagicPrompt, whose slot 1 is the render).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReferenceInput {
    pub node: String,
    pub prefix: String,
    pub first: usize,
}

fn json_format() -> String {
    "json".into()
}
fn yes() -> bool {
    true
}
fn two() -> f64 {
    2.0
}
fn seed_name() -> String {
    "seed".into()
}

const KREA_2_TURBO_WORKFLOW: &str = include_str!("../workflows/krea_2_turbo_edit.json");
/// From Comfy-Org's `image_ideogram_4_6_image_edit` workflow template (MIT; see ASSETS.md),
/// converted to API format for a region edit.
const IDEOGRAM_4_6_WORKFLOW: &str = include_str!("../workflows/ideogram_4_6_edit.json");

/// The second built-in preset.
pub const IDEOGRAM_4_6: &str = "ideogram_4_6";

/// The built-in presets' names, the default first.
pub const BUILTIN: &[&str] = &[DEFAULT_PRESET, IDEOGRAM_4_6];

/// The built-in preset `name`.
pub fn builtin(name: &str) -> Option<Preset> {
    match name {
        "krea_2_turbo" => {
            let workflow = serde_json::from_str::<Map<String, Value>>(KREA_2_TURBO_WORKFLOW).ok()?;
            let node = |node: &str, input: &str| NodeRef { node: node.into(), input: input.into() };
            let mut sampler = Map::new();
            sampler.insert("steps".into(), 8.into());
            sampler.insert("cfg".into(), 1.0.into());
            sampler.insert("sampler_name".into(), "euler".into());
            sampler.insert("scheduler".into(), "simple".into());
            sampler.insert("denoise".into(), 1.0.into());
            Some(Preset {
                description: "Krea 2 Turbo: fast 8-step masked inpaint; pixels outside the boxes stay identical".into(),
                workflow,
                base_image_node: node("4", "image"),
                mask_image_node: Some(node("5", "image")),
                region_prompt_node: None,
                region_prompt_format: json_format(),
                global_prompt_node: Some(node("6", "text")),
                fold_regions_into_global: true,
                sampler_node: Some("13".into()),
                sampler_overrides: sampler,
                randomize_seed: true,
                seed_input: seed_name(),
                comfy_url: None,
                reference_inputs: vec![],
                max_references: 0,
                magic_prompt_node: None,
                output_node: "16".into(),
                // The graph samples at about 1 MP and scales back, so this sets only the placed
                // image's resolution.
                export_scale: 1.0,
                mask_feather: 4.0,
            })
        }
        "ideogram_4_6" => {
            let workflow = serde_json::from_str::<Map<String, Value>>(IDEOGRAM_4_6_WORKFLOW).ok()?;
            let node = |node: &str, input: &str| NodeRef { node: node.into(), input: input.into() };
            Some(Preset {
                description: "Ideogram 4.6 dev: reference-image edit in 12 steps; Snapback and the mask keep pixels outside the boxes identical"
                    .into(),
                workflow,
                base_image_node: node("4", "image"),
                // Also Ideogram46Snapback's mask (grown by 8 px), so the edit stays inside the boxes.
                mask_image_node: Some(node("5", "image")),
                region_prompt_node: None,
                region_prompt_format: json_format(),
                // The prompt as typed; the Magic Prompt rewriter (23) and the switch (24) read it.
                global_prompt_node: Some(node("22", "value")),
                fold_regions_into_global: true,
                sampler_node: Some("13".into()),
                sampler_overrides: Map::new(),
                randomize_seed: true,
                seed_input: "noise_seed".into(),
                comfy_url: None,
                // Slot 1 of the rewriter and slot 0 of the latent are the render: references follow,
                // in the same order in both, as the template's notes ask. Snapback keeps the render alone.
                reference_inputs: vec![
                    ReferenceInput { node: "23".into(), prefix: "images.image".into(), first: 2 },
                    ReferenceInput { node: "10".into(), prefix: "images.image".into(), first: 1 },
                ],
                max_references: 4,
                magic_prompt_node: Some(node("24", "switch")),
                output_node: "20".into(),
                export_scale: 1.0,
                mask_feather: 4.0,
            })
        }
        _ => None,
    }
}

/// The name a built-in preset is shown by.
pub fn builtin_label(name: &str) -> &'static str {
    match name {
        "krea_2_turbo" => "Krea 2 Turbo",
        "ideogram_4_6" => "Ideogram 4.6",
        _ => "",
    }
}

/// The model files a built-in preset needs in ComfyUI's `models/` folder: `(folder, file)`.
pub fn builtin_models(name: &str) -> &'static [(&'static str, &'static str)] {
    match name {
        "krea_2_turbo" => &[
            ("diffusion_models", "krea2_turbo_bf16.safetensors"),
            ("text_encoders", "qwen3vl_4b_fp8_scaled.safetensors"),
            ("vae", "qwen_image_vae.safetensors"),
        ],
        "ideogram_4_6" => &[
            ("diffusion_models", "ideogram_4.6_int8_convrot.safetensors"),
            ("text_encoders", "qwen3vl_8b_fp8_scaled.safetensors"),
            ("vae", "flux2-vae.safetensors"),
            ("loras", "qwen3vl_8b_ideogram_4.6_magic_prompt_lora_bf16.safetensors"),
        ],
        _ => &[],
    }
}

impl Preset {
    /// A preset given as JSON (the keys of the bridge's `config.yaml`, with `workflow` the API
    /// JSON itself), checked: every node it names is in the workflow, and no input still holds a
    /// placeholder.
    pub fn from_json(v: &Value) -> Result<Preset> {
        let p: Preset = serde_json::from_value(v.clone()).map_err(|e| Error::Preset(format!("`preset`: {e}")))?;
        p.check()?;
        Ok(p)
    }

    /// The workflow's nodes, without its comment keys.
    pub fn nodes(&self) -> Map<String, Value> {
        self.workflow.iter().filter(|(k, _)| !k.starts_with('_')).map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// Refuses a preset that can't run: a node it names is missing, or an input still holds
    /// [`PLACEHOLDER_MARK`].
    pub fn check(&self) -> Result<()> {
        let nodes = self.nodes();
        let mut named: Vec<&str> = vec![&self.base_image_node.node, &self.output_node];
        named.extend([&self.mask_image_node, &self.region_prompt_node, &self.global_prompt_node].into_iter().flatten().map(|r| r.node.as_str()));
        named.extend(self.sampler_node.as_deref());
        named.extend(self.reference_inputs.iter().map(|r| r.node.as_str()));
        named.extend(self.magic_prompt_node.as_ref().map(|r| r.node.as_str()));
        if let Some(missing) = named.into_iter().find(|n| !nodes.contains_key(*n)) {
            return Err(Error::Preset(format!("the workflow has no node `{missing}`: check the preset's node ids")));
        }
        if !matches!(self.region_prompt_format.as_str(), "json" | "text") {
            return Err(Error::Preset("`region_prompt_format` must be \"json\" or \"text\"".into()));
        }
        if !(self.export_scale.is_finite() && self.export_scale > 0.0) {
            return Err(Error::Preset("`export_scale` must be a positive number".into()));
        }
        let todo = placeholders(&nodes);
        if !todo.is_empty() {
            return Err(Error::Preset(format!(
                "the preset is not set up for a model yet: its workflow still has placeholder values ({}). Export the model's graph from ComfyUI in API format and map its node ids",
                todo.join(", ")
            )));
        }
        Ok(())
    }
}

/// The inputs of `nodes` that hold a [`PLACEHOLDER_MARK`] value, as `node.input`.
pub fn placeholders(nodes: &Map<String, Value>) -> Vec<String> {
    let mut out = vec![];
    for (id, node) in nodes {
        for (key, val) in node.get("inputs").and_then(Value::as_object).into_iter().flatten() {
            if val.as_str().is_some_and(|s| s.contains(PLACEHOLDER_MARK)) {
                out.push(format!("{id}.{key}"));
            }
        }
    }
    out
}

/// What one run writes into the workflow.
pub struct RunInputs<'a> {
    /// The uploaded render's name, as ComfyUI's upload gave it.
    pub base_image: &'a str,
    pub mask_image: Option<&'a str>,
    pub regions_json: &'a str,
    pub combined_prompt: &'a str,
    pub global_prompt: &'a str,
    /// The sampler's seed, written when its node has a `seed` input; `None` keeps the workflow's.
    pub seed: Option<u64>,
    /// The uploaded reference images, in order.
    pub references: &'a [String],
    /// Turns the prompt rewriter on or off where the preset has one; `None` keeps the workflow's.
    pub magic_prompt: Option<bool>,
}

fn set(wf: &mut Map<String, Value>, r: &NodeRef, value: Value) -> Result<()> {
    let node = wf.get_mut(&r.node).and_then(Value::as_object_mut).ok_or_else(|| Error::Preset(format!("the workflow has no node `{}`", r.node)))?;
    let inputs = node.entry("inputs").or_insert_with(|| Value::Object(Map::new()));
    let inputs = inputs.as_object_mut().ok_or_else(|| Error::Preset(format!("node `{}` has no inputs object", r.node)))?;
    inputs.insert(r.input.clone(), value);
    Ok(())
}

/// The preset's workflow with this run's images, prompts and seed written in.
pub fn patch_workflow(preset: &Preset, run: &RunInputs<'_>) -> Result<Map<String, Value>> {
    let mut wf = preset.nodes();
    set(&mut wf, &preset.base_image_node, run.base_image.into())?;
    if let (Some(r), Some(mask)) = (&preset.mask_image_node, run.mask_image) {
        set(&mut wf, r, mask.into())?;
    }
    if let Some(r) = &preset.region_prompt_node {
        let v = if preset.region_prompt_format == "json" { run.regions_json } else { run.combined_prompt };
        set(&mut wf, r, v.into())?;
    }
    if let Some(r) = &preset.global_prompt_node {
        let folded = preset.fold_regions_into_global && preset.region_prompt_node.is_none();
        set(&mut wf, r, if folded { run.combined_prompt } else { run.global_prompt }.into())?;
    }
    if let Some(id) = &preset.sampler_node {
        let node = wf.get_mut(id).and_then(Value::as_object_mut).ok_or_else(|| Error::Preset(format!("the workflow has no sampler node `{id}`")))?;
        if let Some(inputs) = node.entry("inputs").or_insert_with(|| Value::Object(Map::new())).as_object_mut() {
            inputs.extend(preset.sampler_overrides.clone());
            if let Some(seed) = run.seed.filter(|_| inputs.contains_key(&preset.seed_input)) {
                inputs.insert(preset.seed_input.clone(), seed.into());
            }
        }
    }
    if !run.references.is_empty() {
        if preset.reference_inputs.is_empty() || preset.max_references == 0 {
            return Err(Error::Preset("this model takes no reference images: remove them, or choose a model that takes them (Ideogram 4.6)".into()));
        }
        if run.references.len() > preset.max_references {
            return Err(Error::Preset(format!("this model takes at most {} reference images", preset.max_references)));
        }
        for (i, image) in run.references.iter().enumerate() {
            let (load, px, grid) = (format!("vc_ref{}", i + 1), format!("vc_ref{}_px", i + 1), format!("vc_ref{}_grid", i + 1));
            // Scaled as the render is: about 1 MP, then onto the 32 px grid.
            wf.insert(load.clone(), json!({ "class_type": "LoadImage", "inputs": { "image": image } }));
            wf.insert(
                px.clone(),
                json!({ "class_type": "ResizeImageMaskNode", "inputs": { "input": [load, 0], "resize_type": "scale total pixels", "resize_type.megapixels": 1.0, "scale_method": "lanczos" } }),
            );
            wf.insert(
                grid.clone(),
                json!({ "class_type": "ResizeImageMaskNode", "inputs": { "input": [px, 0], "resize_type": "stretch to multiple", "resize_type.multiple": 32, "scale_method": "lanczos" } }),
            );
            for r in &preset.reference_inputs {
                set(&mut wf, &NodeRef { node: r.node.clone(), input: format!("{}{}", r.prefix, r.first + i) }, json!([grid, 0]))?;
            }
        }
    }
    if let (Some(r), Some(on)) = (&preset.magic_prompt_node, run.magic_prompt) {
        set(&mut wf, r, on.into())?;
    }
    if !wf.contains_key(&preset.output_node) {
        return Err(Error::Preset(format!("the workflow has no output node `{}`", preset.output_node)));
    }
    Ok(wf)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn inputs<'a>() -> RunInputs<'a> {
        RunInputs {
            base_image: "vc_ab_1.png",
            mask_image: Some("vc_mask_ab_1.png"),
            regions_json: "{}",
            combined_prompt: "style\n[region_1] red",
            global_prompt: "style",
            seed: Some(42),
            references: &[],
            magic_prompt: None,
        }
    }

    #[test]
    fn the_krea_preset_is_set_up_and_writes_its_inputs() {
        let p = builtin(DEFAULT_PRESET).unwrap();
        p.check().unwrap();
        let wf = patch_workflow(&p, &inputs()).unwrap();
        assert_eq!(wf["4"]["inputs"]["image"], "vc_ab_1.png");
        assert_eq!(wf["5"]["inputs"]["image"], "vc_mask_ab_1.png");
        assert_eq!(wf["6"]["inputs"]["text"], "style\n[region_1] red", "no region node: the regions fold into the prompt");
        assert_eq!(wf["13"]["inputs"]["seed"], 42);
        assert_eq!(wf["13"]["inputs"]["steps"], 8);
        assert!(!wf.contains_key("_comment"));
    }

    #[test]
    fn the_ideogram_preset_seeds_its_noise_and_masks_snapback() {
        let p = builtin(IDEOGRAM_4_6).unwrap();
        p.check().unwrap();
        let wf = patch_workflow(&p, &inputs()).unwrap();
        assert_eq!(wf["13"]["inputs"]["noise_seed"], 42);
        assert_eq!(wf["5"]["inputs"]["image"], "vc_mask_ab_1.png");
        assert_eq!(wf["18"]["class_type"], "Ideogram46Snapback");
        assert_eq!(wf["18"]["inputs"]["mask"][0], "17", "Snapback takes the grown region mask");
        assert_eq!(wf["17"]["inputs"]["mask"][0], "5");
        assert_eq!(wf["20"]["class_type"], "SaveImage");
    }

    #[test]
    fn references_follow_the_render_in_both_ideogram_inputs_and_krea_refuses_them() {
        let p = builtin(IDEOGRAM_4_6).unwrap();
        let refs = vec!["vc_ref_a.png".to_string(), "vc_ref_b.png".to_string()];
        let run = RunInputs { references: &refs, magic_prompt: Some(false), ..inputs() };
        let wf = patch_workflow(&p, &run).unwrap();
        assert_eq!(wf["vc_ref1"]["inputs"]["image"], "vc_ref_a.png");
        assert_eq!(wf["vc_ref2"]["inputs"]["image"], "vc_ref_b.png");
        // The render stays slot 1 of the rewriter and slot 0 of the latent; references come after, in order.
        assert_eq!(wf["23"]["inputs"]["images.image1"][0], "8");
        assert_eq!(wf["23"]["inputs"]["images.image2"][0], "vc_ref1_grid");
        assert_eq!(wf["23"]["inputs"]["images.image3"][0], "vc_ref2_grid");
        assert_eq!(wf["10"]["inputs"]["images.image0"][0], "8");
        assert_eq!(wf["10"]["inputs"]["images.image1"][0], "vc_ref1_grid");
        assert_eq!(wf["10"]["inputs"]["images.image2"][0], "vc_ref2_grid");
        assert_eq!(wf["18"]["inputs"]["reference"][0], "4", "Snapback gets the render only");
        assert_eq!(wf["24"]["inputs"]["switch"], false, "Magic Prompt off sends the prompt as typed");
        assert_eq!(wf["22"]["inputs"]["value"], "style\n[region_1] red");
        let too_many: Vec<String> = (0..5).map(|i| format!("r{i}.png")).collect();
        assert!(patch_workflow(&p, &RunInputs { references: &too_many, ..inputs() }).is_err());
        let krea = builtin(DEFAULT_PRESET).unwrap();
        let e = patch_workflow(&krea, &RunInputs { references: &refs, ..inputs() }).unwrap_err().to_string();
        assert!(e.contains("no reference images"), "{e}");
    }

    #[test]
    fn a_placeholder_workflow_is_refused() {
        let v = json!({"workflow": {"1": {"class_type": "LoadImage", "inputs": {"image": "REPLACE_ME"}}, "2": {"class_type": "SaveImage", "inputs": {}}},
            "base_image_node": {"node": "1", "input": "image"}, "output_node": "2"});
        assert!(Preset::from_json(&v).unwrap_err().to_string().contains("1.image"));
    }

    #[test]
    fn a_preset_naming_a_missing_node_is_refused() {
        let v = json!({"workflow": {"1": {"class_type": "LoadImage", "inputs": {}}}, "base_image_node": {"node": "1", "input": "image"}, "output_node": "9"});
        assert!(Preset::from_json(&v).unwrap_err().to_string().contains("`9`"));
    }
}
