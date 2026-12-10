//! AI Edit panel (Window › AI Edit): marks areas of the artwork with comments and sends them through
//! a model in ComfyUI, the same run as Object › ComfyUI Region Edit….
//!
//! Add Comment runs `comfyui.comment`, which boxes the selection on the `@ai-edit` layer with the
//! comment as its note. The list shows the comments `comfyui.comments` finds, each with Select
//! (`select.set`) and Delete (`edit.clear`). Generate starts `comfyui.edit` with the model, style
//! prompt, seed and Vectorize chosen here, off the UI thread ([`crate::comfy_runs`]), with its
//! progress and Cancel; Check asks `comfyui.status` whether the server answers. The panel changes
//! the document only through those commands.

use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Progress, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::Row;
use craft::ui::pickers::Select;
use craft::ui::text::TextField;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_engine::cmd::comfyui::{DEFAULT_PRESET, PRESETS as BUILTIN, preset_label as builtin_label};

use crate::VectorcraftApp;

pub const ID: &str = "aiEdit";

/// The comments listed, and the document revision they were read at.
#[derive(Default)]
struct Listed {
    at: Option<(u64, u64)>,
    comments: Vec<(u64, String)>,
    layer_prompt: String,
}

/// What the panel keeps between frames.
pub struct AiEditPanel {
    comment: String,
    preset: &'static str,
    prompt: String,
    seed: String,
    trace: bool,
    url: String,
    /// What the last Check found.
    checked: Option<String>,
    listed: Listed,
}

impl Default for AiEditPanel {
    fn default() -> Self {
        Self {
            comment: String::new(),
            preset: DEFAULT_PRESET,
            prompt: String::new(),
            seed: String::new(),
            trace: false,
            url: vectorcraft_engine::cmd::comfyui::default_url(),
            checked: None,
            listed: Listed::default(),
        }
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

/// The params Generate runs `comfyui.edit` with; why not, when the seed isn't a whole number.
fn edit_params(p: &AiEditPanel) -> Result<Value, String> {
    let mut v = json!({ "preset": p.preset, "trace": p.trace, "url": p.url.trim() });
    if !p.prompt.trim().is_empty() {
        v["prompt"] = json!(p.prompt.trim());
    }
    let seed = p.seed.trim();
    if !seed.is_empty() {
        let n: u64 = seed.parse().map_err(|_| crate::i18n::msg("The seed must be a whole number, or empty for a random one"))?;
        v["seed"] = json!(n);
    }
    Ok(v)
}

fn report(app: &mut VectorcraftApp, r: Result<Value, String>) {
    if let Err(e) = r {
        app.status(e);
    }
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    if app.session.active().is_none() {
        Text::new(tl!("Open a document to mark areas for AI Edit")).shade(Shade::Muted).show(ui);
        return;
    }
    refresh(app);
    Text::new(tl!("Select artwork, describe how it should change, and add the comment. Generate sends every comment through the model in ComfyUI."))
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

    // The model and its settings.
    Divider::horizontal().show(ui);
    let models: Vec<Entry<&'static str>> = BUILTIN.iter().map(|n| Entry::new(*n, builtin_label(n))).collect();
    Field::new(tl!("Model:")).show(ui, |ui, _| {
        let picked = Select::new(tl!("Model:"), Bind::given(app.ai_edit.preset), &models).show(ui).events.committed().copied();
        if let Some(p) = picked {
            app.ai_edit.preset = p;
        }
    });
    let hint = if app.ai_edit.listed.layer_prompt.is_empty() {
        crate::i18n::msg("Optional: the look of the whole edit")
    } else {
        app.ai_edit.listed.layer_prompt.clone()
    };
    TextField::new(tl!("Style prompt:"), Bind::bound(&mut app.ai_edit.prompt)).placeholder(hint).show(ui);
    TextField::new(tl!("Seed:"), Bind::bound(&mut app.ai_edit.seed)).placeholder(tl!("Random")).show(ui);
    let out = Checkbox::new(Bind::given(app.ai_edit.trace)).label(tl!("Vectorize the result (Image Trace)")).id_salt("ai-edit-trace").show(ui);
    if let Some(on) = out.value().copied() {
        app.ai_edit.trace = on;
    }
    TextField::new(tl!("ComfyUI address:"), Bind::bound(&mut app.ai_edit.url)).show(ui);
    if Button::new(tl!("Check")).show(ui).clicked() {
        let v = app.run("comfyui.status", json!({ "url": app.ai_edit.url.trim() }));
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

    // Generate, or the run going on.
    Divider::horizontal().show(ui);
    if let Some((fraction, step)) = crate::comfy_runs::progress(app) {
        Progress::new(fraction.unwrap_or(0.0)).label(step).show(ui);
        if Button::new(tl!("Cancel")).show(ui).clicked() {
            let r = app.run("comfyui.cancelRuns", json!({}));
            report(app, r);
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    } else {
        let ready = !comments.is_empty();
        if Button::new(tl!("Generate")).enabled(ready).show(ui).clicked() {
            let r = edit_params(&app.ai_edit).and_then(|p| crate::comfy_runs::start(app, p));
            report(app, r);
        }
        if !ready {
            Text::new(tl!("Add a comment to generate")).shade(Shade::Muted).show(ui);
        }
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
        assert!(!text.contains("No comments yet"));
    }

    #[test]
    fn generate_sends_only_what_was_given_and_refuses_a_bad_seed() {
        let mut p = AiEditPanel { url: " http://h:1 ".into(), ..AiEditPanel::default() };
        let v = edit_params(&p).unwrap();
        assert_eq!(v["url"], "http://h:1");
        assert!(v.get("prompt").is_none() && v.get("seed").is_none(), "empty fields take the defaults");
        p.seed = "12".into();
        p.prompt = " ink ".into();
        let v = edit_params(&p).unwrap();
        assert_eq!((v["seed"].as_u64(), v["prompt"].as_str()), (Some(12), Some("ink")));
        p.seed = "twelve".into();
        assert!(edit_params(&p).is_err());
    }
}
