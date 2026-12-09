//! ComfyUI Region Edit in the app ([`crate::comfy_runs`]): the dialog's OK runs ComfyUI off the UI
//! thread, and what comes back is placed as one undo step; Cancel changes nothing.

use serde_json::json;
use vectorcraft_engine::Session;

use crate::{VectorcraftApp, comfy_runs};

/// An app with a 100 × 100 pt document whose `@ai-edit` layer holds one box; runs go off the UI
/// thread.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("layer.new", json!({"name": "@ai-edit: ink"})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    app.comfy_runs.off_the_ui_thread = true;
    app
}

fn layers(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.layers.len()
}

#[test]
fn a_run_goes_on_in_the_background_and_lands_as_one_undo_step() {
    let fake = vectorcraft_comfy::fake::start("16").unwrap();
    fake.state.lock().unwrap().polls_before_done = 2;
    let mut app = app();
    let before = layers(&app);
    let r = comfy_runs::start(&mut app, json!({"url": fake.url})).unwrap();
    assert_eq!(r["background"], true);
    assert_eq!(layers(&app), before, "nothing changes while ComfyUI runs");
    comfy_runs::finish_all(&mut app);
    assert_eq!(layers(&app), before + 1);
    assert_eq!(fake.state.lock().unwrap().queued.len(), 1, "ComfyUI ran once");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(layers(&app), before);
}

#[test]
fn cancel_changes_nothing_and_stops_comfyui() {
    let fake = vectorcraft_comfy::fake::start("16").unwrap();
    fake.state.lock().unwrap().polls_before_done = usize::MAX;
    let mut app = app();
    let before = layers(&app);
    comfy_runs::start(&mut app, json!({"url": fake.url})).unwrap();
    assert_eq!(app.run("comfyui.cancelRuns", json!({})).unwrap()["cancelled"], 1);
    comfy_runs::finish_all(&mut app);
    assert_eq!(layers(&app), before);
}

#[test]
fn nothing_to_edit_fails_before_anything_runs() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.comfy_runs.off_the_ui_thread = true;
    assert!(comfy_runs::start(&mut app, json!({})).unwrap_err().contains("@ai-edit"));
    assert!(app.comfy_runs.running.is_empty());
}
