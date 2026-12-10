//! AI Edit: the prompt popover of the Contextual Task Bar's AI Edit button and of the AI Edit tool,
//! and the AI Edit panel (Window › AI Edit) that manages the comments and shares the popover's
//! settings.
//!
//! The popover edits the selection (`comfyui.editSelection`'s regions) or, from the AI Edit tool,
//! the area dragged or the comment clicked: Add Comment marks it (`comfyui.comment`, or
//! `attributes.set` for a comment clicked), and Generate marks it and sends every comment through
//! the model (`comfyui.edit`). Both take the model, Whole Image or Per Area, the style presets, the
//! reference images (art selected on the artboards, or an image file) and the prompt expansion
//! chosen here, and run off the UI thread ([`crate::comfy_runs`]) with progress and Cancel. The
//! panel adds the comment list, the style prompt, the seed, Vectorize and the server settings,
//! the local captioner's included. The settings are kept in `AI Edit.json` next to the preferences.

use std::path::PathBuf;

use craft::ui::buttons::Button;
use craft::ui::choice::{Checkbox, Segmented};
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Progress, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::Row;
use craft::ui::pickers::Select;
use craft::ui::text::TextField;
use egui::Ui;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_engine::cmd::comfyui::{DEFAULT_PRESET, PRESETS as BUILTIN, preset_label as builtin_label};

use crate::VectorcraftApp;

pub const ID: &str = "aiEdit";

/// The UI command that opens the popover for the selection (keyboard access to the bar's button).
pub const OPEN: &str = "comfyui.openAiEdit";

/// The settings file, next to the preferences.
pub const SETTINGS_FILE: &str = "AI Edit.json";

/// The models whose prompt can be expanded into a caption.
const EXPANDS: &[&str] = &["ideogram_4_6"];

/// What the popover and the panel keep between runs and launches.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub preset: String,
    /// `whole` (one generation per artboard) or `areas` (one per box).
    pub mode: String,
    /// `auto` (the local captioner when it is set up and the model takes it, else off), `off`,
    /// `local` or `magic`.
    pub expansion: String,
    pub styles: Vec<String>,
    pub trace: bool,
    pub comfy_url: String,
    /// The local captioner: an OpenAI-style chat server such as Splash, and the model it runs.
    pub captioner_url: String,
    pub captioner_model: String,
    /// Ask ComfyUI to free its memory before captioning.
    pub free_comfy: bool,
    /// `edit` (Ideogram's instruction caption, its format for edits) or `layout` (its
    /// text-to-image caption with boxes VectorCraft places).
    pub caption_format: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            preset: DEFAULT_PRESET.into(),
            mode: "whole".into(),
            expansion: "auto".into(),
            styles: vec![],
            trace: false,
            comfy_url: vectorcraft_engine::cmd::comfyui::default_url(),
            captioner_url: String::new(),
            captioner_model: String::new(),
            free_comfy: true,
            caption_format: "edit".into(),
        }
    }
}

impl Settings {
    fn captioner_set_up(&self) -> bool {
        !self.captioner_url.trim().is_empty() && !self.captioner_model.trim().is_empty()
    }

    /// The expansion a run uses: `auto` resolved, and none the model can't take.
    pub fn expansion(&self) -> &'static str {
        if !EXPANDS.contains(&self.preset.as_str()) {
            return "off";
        }
        match self.expansion.as_str() {
            "local" | "auto" if self.captioner_set_up() => "local",
            "magic" => "magic",
            _ => "off",
        }
    }
}

/// Where the popover edits.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// The selected artwork's area (the bar's button, or the open command).
    Selection,
    /// An area the AI Edit tool dragged, or the comment it clicked (`id`).
    Area { rect: [f64; 4], id: Option<u64> },
}

/// The comments listed, and the document revision they were read at.
#[derive(Default)]
struct Listed {
    at: Option<(u64, u64)>,
    comments: Vec<(u64, String)>,
    layer_prompt: String,
}

/// What the popover and the panel keep between frames.
#[derive(Default)]
pub struct AiEditPanel {
    pub settings: Settings,
    /// The settings as last saved, and where.
    saved: Settings,
    path: Option<PathBuf>,
    comment: String,
    prompt: String,
    seed: String,
    /// What the last Check found.
    checked: Option<String>,
    listed: Listed,
    /// The popover's instruction.
    pub request: String,
    /// The reference images: a label and the `references` entry.
    pub references: Vec<(String, Value)>,
    /// The popover the tool or the open command shows, and where it edits.
    pub open: bool,
    pub target: Option<Target>,
    /// The caption the last run wrote, and the text to run instead when `use_caption` is on.
    pub last_caption: Option<String>,
    caption: String,
    use_caption: bool,
}

/// Keeps the settings in `dir`'s `AI Edit.json` from now on, taking those saved there.
pub fn attach(app: &mut VectorcraftApp, dir: PathBuf) {
    let path = dir.join(SETTINGS_FILE);
    let settings = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Settings>(&b).ok()).unwrap_or_default();
    app.ai_edit.saved = settings.clone();
    app.ai_edit.settings = settings;
    app.ai_edit.path = Some(path);
}

/// Writes the settings when they changed. A failure is said in the status bar.
fn save(app: &mut VectorcraftApp) {
    if app.ai_edit.settings == app.ai_edit.saved {
        return;
    }
    app.ai_edit.saved = app.ai_edit.settings.clone();
    let Some(path) = app.ai_edit.path.clone() else { return };
    let written = serde_json::to_vec_pretty(&app.ai_edit.settings)
        .map_err(|e| e.to_string())
        .and_then(|b| path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, b)).map_err(|e| e.to_string()));
    if let Err(e) = written {
        app.status(format!("The AI Edit settings can't be saved: {e}"));
    }
}

/// The comments of the active document, read again when it changed.
fn refresh(app: &mut VectorcraftApp) {
    let at = app.session.active().map(|st| (st.uid, st.revision));
    if at.is_none() {
        app.ai_edit.listed = Listed::default();
        return;
    }
    if app.ai_edit.listed.at == at {
        return;
    }
    let v = app.session.execute("comfyui.comments", &json!({})).unwrap_or(Value::Null);
    let comments = v["comments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| Some((c["id"].as_u64()?, c["text"].as_str().unwrap_or("").to_string())))
        .collect();
    let layer_prompt = v["prompt"].as_str().unwrap_or("").to_string();
    app.ai_edit.listed = Listed { at, comments, layer_prompt };
}

/// The params every run takes from the settings, references, seed and caption; why not, when the
/// seed isn't a whole number.
fn run_params(p: &AiEditPanel) -> Result<Value, String> {
    let s = &p.settings;
    let mut v = json!({ "preset": s.preset, "mode": s.mode, "trace": s.trace, "url": s.comfy_url.trim() });
    if !s.styles.is_empty() {
        v["style"] = json!(s.styles);
    }
    if !p.references.is_empty() {
        v["references"] = Value::Array(p.references.iter().map(|(_, r)| r.clone()).collect());
    }
    let expansion = s.expansion();
    if expansion != "off" {
        v["expansion"] = json!(expansion);
    }
    if expansion == "local" {
        v["captioner"] = json!({ "url": s.captioner_url.trim(), "model": s.captioner_model.trim(), "freeComfy": s.free_comfy });
        v["captionFormat"] = json!(if s.caption_format == "layout" { "layout" } else { "edit" });
    }
    if p.use_caption && !p.caption.trim().is_empty() && EXPANDS.contains(&s.preset.as_str()) {
        v["caption"] = json!(p.caption.trim());
    }
    let seed = p.seed.trim();
    if !seed.is_empty() {
        let n: u64 = seed.parse().map_err(|_| crate::i18n::msg("The seed must be a whole number, or empty for a random one"))?;
        v["seed"] = json!(n);
    }
    Ok(v)
}

/// The params the panel's Generate runs `comfyui.edit` with.
fn edit_params(p: &AiEditPanel) -> Result<Value, String> {
    let mut v = run_params(p)?;
    if !p.prompt.trim().is_empty() {
        v["prompt"] = json!(p.prompt.trim());
    }
    Ok(v)
}

fn report(app: &mut VectorcraftApp, r: Result<Value, String>) {
    if let Err(e) = r {
        app.status(e);
    }
}

/// Opens the popover over `target`, with the clicked comment's text to edit.
pub fn open(app: &mut VectorcraftApp, target: Target) {
    refresh(app);
    if let Target::Area { id: Some(id), .. } = &target
        && let Some((_, text)) = app.ai_edit.listed.comments.iter().find(|(c, _)| c == id)
    {
        app.ai_edit.request = text.clone();
    }
    app.ai_edit.target = Some(target);
    app.ai_edit.open = true;
}

/// The AI Edit tool's request (`Dialog("aiEdit", {rect, id?})`).
pub fn open_from_tool(app: &mut VectorcraftApp, p: &Value) {
    let r: Vec<f64> = p["rect"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
    let [x, y, w, h] = r[..] else { return };
    open(app, Target::Area { rect: [x, y, w, h], id: p["id"].as_u64() });
}

/// The open command: the popover for the selection.
pub fn open_for_selection(app: &mut VectorcraftApp) -> Result<Value, String> {
    if app.session.active().is_none_or(|st| st.selection.is_empty()) {
        return Err(crate::i18n::msg("Select the artwork to edit with AI Edit"));
    }
    open(app, Target::Selection);
    Ok(json!({ "open": true }))
}

/// Marks the area with its instruction: a new comment, or the clicked one's new text.
fn mark(app: &mut VectorcraftApp, rect: [f64; 4], id: Option<u64>, text: &str) -> Result<(), String> {
    match id {
        Some(id) => app.run("attributes.set", json!({ "id": id, "note": text })).map(|_| ()),
        None => app.run("comfyui.comment", json!({ "text": text, "rect": rect })).map(|_| ()),
    }
}

/// The popover's Generate (or, with `only_mark`, Add Comment) for `target`.
fn popover_run(app: &mut VectorcraftApp, target: &Target, only_mark: bool) -> Result<(), String> {
    let text = app.ai_edit.request.trim().to_string();
    if text.is_empty() {
        return Err(crate::i18n::msg("Describe the edit first"));
    }
    let params = run_params(&app.ai_edit)?;
    match target {
        Target::Selection if only_mark => {
            app.run("comfyui.comment", json!({ "text": text }))?;
        }
        Target::Selection => {
            // The selection's area, padded, without a comment box, run as comfyui.edit with it.
            let mut p = params;
            p["prompt"] = json!(text);
            let q = vectorcraft_engine::cmd::comfyui::selection_edit_params(&mut app.session, &p).map_err(|e| e.to_string())?;
            crate::comfy_runs::start(app, q)?;
        }
        Target::Area { rect, id } => {
            mark(app, *rect, *id, &text)?;
            if !only_mark {
                crate::comfy_runs::start(app, params)?;
            }
        }
    }
    app.ai_edit.request.clear();
    // The bar's popover stays for the next comment; the tool's closes, its area marked.
    if !only_mark || matches!(target, Target::Area { .. }) {
        app.ai_edit.open = false;
        app.ai_edit.target = None;
    }
    Ok(())
}

/// The model, mode, expansion, style presets and references, shared by the popover and the panel.
fn choices(app: &mut VectorcraftApp, ui: &mut Ui, salt: &'static str) {
    let models: Vec<Entry<&'static str>> = BUILTIN.iter().map(|n| Entry::new(*n, builtin_label(n))).collect();
    let current = BUILTIN.iter().copied().find(|n| *n == app.ai_edit.settings.preset).unwrap_or(DEFAULT_PRESET);
    Field::new(tl!("Model:")).show(ui, |ui, _| {
        let picked = Select::new(tl!("Model:"), Bind::given(current), &models).id_salt((salt, "model")).show(ui).events.committed().copied();
        if let Some(p) = picked {
            app.ai_edit.settings.preset = p.to_string();
        }
    });
    let modes = [Entry::new("whole", tl!("Whole Image")), Entry::new("areas", tl!("Per Area"))];
    let mode = if app.ai_edit.settings.mode == "areas" { "areas" } else { "whole" };
    let mut picked = mode;
    Field::new(tl!("Generate:")).show(ui, |ui, _| {
        Segmented::new(tl!("Generate:"), Bind::bound(&mut picked), &modes).id_salt((salt, "mode")).show(ui);
    });
    if picked != mode {
        app.ai_edit.settings.mode = picked.to_string();
    }
    if EXPANDS.contains(&app.ai_edit.settings.preset.as_str()) {
        let ways = [Entry::new("off", tl!("Off")), Entry::new("local", tl!("Local Captioner")), Entry::new("magic", tl!("Magic Prompt (slow)"))];
        let now = match app.ai_edit.settings.expansion.as_str() {
            "local" => "local",
            "magic" => "magic",
            "off" => "off",
            _ => app.ai_edit.settings.expansion(),
        };
        let mut way = now;
        Field::new(tl!("Prompt expansion:")).show(ui, |ui, _| {
            Select::new(tl!("Prompt expansion:"), Bind::bound(&mut way), &ways).id_salt((salt, "expansion")).show(ui);
        });
        if way != now {
            app.ai_edit.settings.expansion = way.to_string();
        }
        if way == "local" && !app.ai_edit.settings.captioner_set_up() {
            Text::new(tl!("Set the local captioner's address and model in the AI Edit panel")).shade(Shade::Muted).show(ui);
        }
    }

    // The style presets, as chips that toggle.
    Text::new(tl!("Style:")).show(ui);
    let styles = vectorcraft_engine::cmd::comfyui::style_presets();
    ui.horizontal_wrapped(|ui| {
        for (id, label) in &styles {
            let on = app.ai_edit.settings.styles.contains(id);
            let out = Checkbox::new(Bind::given(on)).label(label.clone()).id_salt((salt, "style", id.as_str())).show(ui);
            if let Some(next) = out.value().copied().filter(|n| *n != on) {
                if next {
                    app.ai_edit.settings.styles.push(id.clone());
                } else {
                    app.ai_edit.settings.styles.retain(|s| s != id);
                }
            }
        }
    });

    // The reference images.
    Text::new(tl!("Reference images:")).show(ui);
    let mut remove = None;
    for (i, (label, _)) in app.ai_edit.references.iter().enumerate() {
        Row::new().id_salt((salt, "ref", i)).show(ui, |ui, _| {
            Text::new(label.clone()).show(ui);
            if Button::new(tl!("Remove")).id_salt((salt, "ref-remove", i)).show(ui).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        app.ai_edit.references.remove(i);
    }
    let selected: Vec<u64> = app.session.active().map(|st| st.selection.objects.iter().map(|id| id.0).collect()).unwrap_or_default();
    let mut pick_file = false;
    Row::new().id_salt((salt, "ref-add")).show(ui, |ui, _| {
        if Button::new(tl!("Use Selection")).id_salt((salt, "ref-sel")).enabled(!selected.is_empty()).show(ui).clicked() {
            for id in &selected {
                let label = crate::i18n::fmt(crate::i18n::t("Artwork #{id}"), &[("id", &id.to_string())]);
                app.ai_edit.references.push((label, json!(id)));
            }
        }
        pick_file = Button::new(tl!("Add Image File…")).id_salt((salt, "ref-file")).show(ui).clicked();
    });
    if pick_file {
        let r = crate::io::pick_image(app, |app, path| {
            let name = std::path::Path::new(&path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
            app.ai_edit.references.push((name, json!({ "path": path })));
            Ok(json!({}))
        });
        report(app, r);
    }
    if !app.ai_edit.references.is_empty() && !EXPANDS.contains(&app.ai_edit.settings.preset.as_str()) {
        Text::new(tl!("This model takes no reference images: choose Ideogram 4.6")).shade(Shade::Muted).show(ui);
    }
}

/// The caption the last run wrote, to read, change and run again.
fn caption_rows(app: &mut VectorcraftApp, ui: &mut Ui, salt: &'static str) {
    let Some(last) = app.ai_edit.last_caption.clone() else { return };
    let out =
        Checkbox::new(Bind::given(app.ai_edit.use_caption)).label(tl!("Caption used: edit it and run it again")).id_salt((salt, "caption")).show(ui);
    if let Some(on) = out.value().copied() {
        app.ai_edit.use_caption = on;
        if on && app.ai_edit.caption.is_empty() {
            app.ai_edit.caption = serde_json::from_str::<Value>(&last).ok().and_then(|v| serde_json::to_string_pretty(&v).ok()).unwrap_or(last);
        }
    }
    if app.ai_edit.use_caption {
        TextField::new(tl!("Caption:"), Bind::bound(&mut app.ai_edit.caption)).lines(8).id_salt((salt, "caption-text")).show(ui);
    }
}

/// The run going on, with Cancel; `false` when none is.
fn running_rows(app: &mut VectorcraftApp, ui: &mut Ui, salt: &'static str) -> bool {
    let Some((fraction, step)) = crate::comfy_runs::progress(app) else { return false };
    Progress::new(fraction.unwrap_or(0.0)).label(step).show(ui);
    if Button::new(tl!("Cancel")).id_salt((salt, "cancel")).show(ui).clicked() {
        let r = app.run("comfyui.cancelRuns", json!({}));
        report(app, r);
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    true
}

/// The popover's body for `target`.
pub fn popover(app: &mut VectorcraftApp, ui: &mut Ui, target: &Target) {
    let salt = "ai-edit-popover";
    let field = TextField::new(tl!("Describe the edit:"), Bind::bound(&mut app.ai_edit.request))
        .placeholder(tl!("What should this area become?"))
        .submits()
        .id_salt((salt, "request"))
        .show(ui);
    let entered = field.events.committed().is_some() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    choices(app, ui, salt);
    caption_rows(app, ui, salt);
    if running_rows(app, ui, salt) {
        save(app);
        return;
    }
    let ready = !app.ai_edit.request.trim().is_empty();
    let mut run = None;
    Row::new().id_salt((salt, "buttons")).show(ui, |ui, _| {
        if Button::new(tl!("Add Comment")).id_salt((salt, "mark")).enabled(ready).show(ui).clicked() {
            run = Some(true);
        }
        if Button::new(tl!("Generate")).id_salt((salt, "generate")).enabled(ready).show(ui).clicked() {
            run = Some(false);
        }
    });
    if entered && ready {
        run = Some(false);
    }
    if let Some(only_mark) = run
        && let Err(e) = popover_run(app, target, only_mark)
    {
        app.status(e);
    }
    save(app);
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    if app.session.active().is_none() {
        Text::new(tl!("Open a document to mark areas for AI Edit")).shade(Shade::Muted).show(ui);
        settings_rows(app, ui);
        save(app);
        return;
    }
    refresh(app);
    Text::new(tl!("Select artwork and use AI Edit in the task bar, or drag areas with the AI Edit tool. Generate sends every comment through the model in ComfyUI."))
        .shade(Shade::Muted)
        .show(ui);

    // Adding a comment.
    TextField::new(tl!("Comment:"), Bind::bound(&mut app.ai_edit.comment))
        .lines(3)
        .placeholder(tl!("What should the selected area become?"))
        .show(ui);
    let selected = app.session.active().is_some_and(|st| !st.selection.is_empty());
    let can_add = selected && !app.ai_edit.comment.trim().is_empty();
    if Button::new(tl!("Add Comment")).enabled(can_add).show(ui).clicked() {
        let text = app.ai_edit.comment.trim().to_string();
        match app.run("comfyui.comment", json!({ "text": text })) {
            Ok(_) => app.ai_edit.comment.clear(),
            Err(e) => app.status(e),
        }
    }
    if !selected {
        Text::new(tl!("Select the artwork to comment on")).shade(Shade::Muted).show(ui);
    }

    // The comments.
    Divider::horizontal().show(ui);
    let comments = app.ai_edit.listed.comments.clone();
    if comments.is_empty() {
        Text::new(tl!("No comments yet")).shade(Shade::Muted).show(ui);
    }
    for (id, text) in &comments {
        Row::new().id_salt(("ai-edit-comment", id)).show(ui, |ui, _| {
            let shown = if text.is_empty() { crate::i18n::msg("(no text)") } else { text.clone() };
            Text::new(shown).show(ui);
            if Button::new(tl!("Select")).id_salt(("ai-edit-select", id)).show(ui).clicked() {
                let r = app.run("select.set", json!({ "ids": [id] }));
                report(app, r);
            }
            if Button::new(tl!("Delete")).id_salt(("ai-edit-delete", id)).show(ui).clicked() {
                let r = app.run("edit.clear", json!({ "ids": [id] }));
                report(app, r);
            }
        });
    }

    // The choices the popover shares, then the panel's own.
    Divider::horizontal().show(ui);
    choices(app, ui, "ai-edit-panel");
    let hint = if app.ai_edit.listed.layer_prompt.is_empty() {
        crate::i18n::msg("Optional: the look of the whole edit")
    } else {
        app.ai_edit.listed.layer_prompt.clone()
    };
    TextField::new(tl!("Style prompt:"), Bind::bound(&mut app.ai_edit.prompt)).placeholder(hint).show(ui);
    TextField::new(tl!("Seed:"), Bind::bound(&mut app.ai_edit.seed)).placeholder(tl!("Random")).show(ui);
    let out =
        Checkbox::new(Bind::given(app.ai_edit.settings.trace)).label(tl!("Vectorize the result (Image Trace)")).id_salt("ai-edit-trace").show(ui);
    if let Some(on) = out.value().copied() {
        app.ai_edit.settings.trace = on;
    }
    caption_rows(app, ui, "ai-edit-panel");
    settings_rows(app, ui);

    // Generate, or the run going on.
    Divider::horizontal().show(ui);
    if !running_rows(app, ui, "ai-edit-panel") {
        let ready = !comments.is_empty();
        if Button::new(tl!("Generate")).enabled(ready).show(ui).clicked() {
            let r = edit_params(&app.ai_edit).and_then(|p| crate::comfy_runs::start(app, p));
            report(app, r);
        }
        if !ready {
            Text::new(tl!("Add a comment to generate")).shade(Shade::Muted).show(ui);
        }
    }
    save(app);
}

/// The servers: ComfyUI's address with Check, and the local captioner's.
fn settings_rows(app: &mut VectorcraftApp, ui: &mut Ui) {
    Divider::horizontal().show(ui);
    TextField::new(tl!("ComfyUI address:"), Bind::bound(&mut app.ai_edit.settings.comfy_url)).show(ui);
    if Button::new(tl!("Check")).show(ui).clicked() {
        let v = app.run("comfyui.status", json!({ "url": app.ai_edit.settings.comfy_url.trim() }));
        app.ai_edit.checked = Some(match v {
            Ok(v) if v["reachable"] == true => {
                let version = v["version"].as_str().unwrap_or("?").to_string();
                crate::i18n::fmt(crate::i18n::t("ComfyUI {version} answers"), &[("version", &version)])
            }
            Ok(v) => v["error"].as_str().unwrap_or("ComfyUI doesn't answer").to_string(),
            Err(e) => e,
        });
    }
    if let Some(c) = &app.ai_edit.checked {
        Text::new(c.clone()).shade(Shade::Muted).show(ui);
    }
    Text::new(tl!(
        "Local captioner: an OpenAI-style chat server on this computer, such as Splash, that writes Ideogram's detailed caption in seconds. It loads its model when asked and is told to release it after each caption."
    ))
    .shade(Shade::Muted)
    .show(ui);
    TextField::new(tl!("Captioner address:"), Bind::bound(&mut app.ai_edit.settings.captioner_url)).placeholder("http://127.0.0.1:18000").show(ui);
    TextField::new(tl!("Captioner model:"), Bind::bound(&mut app.ai_edit.settings.captioner_model)).show(ui);
    let out = Checkbox::new(Bind::given(app.ai_edit.settings.free_comfy)).label(tl!("Free ComfyUI's memory first")).id_salt("ai-edit-free").show(ui);
    if let Some(on) = out.value().copied() {
        app.ai_edit.settings.free_comfy = on;
    }
    let formats = [
        Entry::new("edit", tl!("Edit instruction (Ideogram's format for edits)")),
        Entry::new("layout", tl!("Layout with boxes (text-to-image format)")),
    ];
    let now = if app.ai_edit.settings.caption_format == "layout" { "layout" } else { "edit" };
    let mut picked = now;
    Field::new(tl!("Caption:")).show(ui, |ui, _| {
        Select::new(tl!("Caption:"), Bind::bound(&mut picked), &formats).id_salt("ai-edit-caption-format").show(ui);
    });
    if picked != now {
        app.ai_edit.settings.caption_format = picked.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_lists_the_comments_and_their_model_choices() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let text = crate::tests::labels::painted_text(&mut app, show);
        assert!(text.contains("No comments yet") && text.contains("Add a comment to generate"), "{text}");
        app.run("comfyui.comment", json!({"text": "a paper boat", "rect": [10, 10, 30, 30]})).unwrap();
        let text = crate::tests::labels::painted_text(&mut app, show);
        assert!(text.contains("a paper boat"), "the new comment is listed: {text}");
        assert!(text.contains("Krea 2 Turbo"), "the model shows: {text}");
        assert!(text.contains("Flat vector") && text.contains("Whole Image"), "the styles and modes show: {text}");
        assert!(!text.contains("No comments yet"));
    }

    #[test]
    fn generate_sends_only_what_was_given_and_refuses_a_bad_seed() {
        let mut p = AiEditPanel::default();
        p.settings.comfy_url = " http://h:1 ".into();
        let v = edit_params(&p).unwrap();
        assert_eq!(v["url"], "http://h:1");
        assert_eq!(v["mode"], "whole");
        assert!(v.get("prompt").is_none() && v.get("seed").is_none() && v.get("expansion").is_none(), "empty fields take the defaults");
        p.seed = "12".into();
        p.prompt = " ink ".into();
        let v = edit_params(&p).unwrap();
        assert_eq!((v["seed"].as_u64(), v["prompt"].as_str()), (Some(12), Some("ink")));
        p.seed = "twelve".into();
        assert!(edit_params(&p).is_err());
    }

    #[test]
    fn the_local_captioner_is_the_default_expansion_once_set_up_for_ideogram() {
        let mut p = AiEditPanel::default();
        p.settings.preset = "ideogram_4_6".into();
        assert_eq!(p.settings.expansion(), "off", "not set up");
        p.settings.captioner_url = "http://127.0.0.1:9".into();
        p.settings.captioner_model = "qwen".into();
        let v = run_params(&p).unwrap();
        assert_eq!(v["expansion"], "local");
        assert_eq!(v["captioner"]["model"], "qwen");
        assert_eq!(v["captionFormat"], "edit", "the instruction caption, Ideogram's format for edits, by default");
        p.settings.preset = "krea_2_turbo".into();
        assert!(run_params(&p).unwrap().get("expansion").is_none(), "Krea takes a plain prompt");
        p.settings.preset = "ideogram_4_6".into();
        p.settings.expansion = "magic".into();
        assert_eq!(run_params(&p).unwrap()["expansion"], "magic");
    }

    #[test]
    fn the_settings_are_kept_next_to_the_preferences() {
        let dir = std::env::temp_dir().join(format!("vc-ai-edit-{}", std::process::id()));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        attach(&mut app, dir.clone());
        app.ai_edit.settings.mode = "areas".into();
        save(&mut app);
        let mut again = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        attach(&mut again, dir.clone());
        assert_eq!(again.ai_edit.settings.mode, "areas");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_tool_opens_the_popover_on_its_area_and_a_clicked_comment_keeps_its_text() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        open_from_tool(&mut app, &json!({"rect": [1, 2, 30, 40]}));
        assert!(app.ai_edit.open);
        assert_eq!(app.ai_edit.target, Some(Target::Area { rect: [1.0, 2.0, 30.0, 40.0], id: None }));
        app.ai_edit.request = "a moon".into();
        let target = app.ai_edit.target.clone().unwrap();
        popover_run(&mut app, &target, true).unwrap();
        let listed = app.run("comfyui.comments", json!({})).unwrap();
        let c = &listed["comments"][0];
        assert_eq!(c["text"], "a moon");
        let id = c["id"].as_u64().unwrap();
        open_from_tool(&mut app, &json!({"id": id, "rect": [1, 2, 30, 40]}));
        assert_eq!(app.ai_edit.request, "a moon", "the clicked comment's text is there to edit");
        app.ai_edit.request = "a sun".into();
        let target = app.ai_edit.target.clone().unwrap();
        popover_run(&mut app, &target, true).unwrap();
        let listed = app.run("comfyui.comments", json!({})).unwrap();
        assert_eq!(listed["comments"].as_array().unwrap().len(), 1);
        assert_eq!(listed["comments"][0]["text"], "a sun");
    }
}
