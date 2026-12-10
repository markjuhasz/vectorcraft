//! ComfyUI region edit (`comfyui.edit`) against a stand-in ComfyUI server
//! (`vectorcraft_comfy::fake`): the boxes on an `@ai-edit` layer become a masked run per artboard,
//! and what comes back lands on a new layer over the artboard as one undo step.

use serde_json::{Value, json};

use crate::*;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap()
}

/// A 200 × 100 pt document with art on its first layer and an `@ai-edit` layer holding one box
/// (60 × 40 at 20, 30) whose note says what to do.
fn marked() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    run(&mut s, "shape.ellipse", json!({"x": 10, "y": 10, "width": 50, "height": 50}));
    run(&mut s, "layer.new", json!({"name": "@ai-edit: flat poster"}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 30, "width": 60, "height": 40}))["id"].as_u64().unwrap();
    run(&mut s, "attributes.set", json!({"id": id, "note": "turn this into a cloud"}));
    s
}

fn layer_names(s: &Session) -> Vec<String> {
    s.doc().unwrap().doc.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect()
}

#[test]
fn an_edit_sends_the_render_mask_and_prompt_and_places_the_result_over_the_artboard() {
    let fake = vectorcraft_comfy::fake::start("16").unwrap();
    let mut s = marked();
    let layers_before = layer_names(&s);
    let r = run(&mut s, "comfyui.edit", json!({"url": fake.url, "seed": 7, "scale": 2}));
    let st = fake.state.lock().unwrap();
    // The render and its mask, at 2 px per point.
    assert_eq!(st.uploads.len(), 2);
    let render = &st.uploads[0].1;
    let mask = image::load_from_memory(&st.uploads[1].1).unwrap().to_luma8();
    assert_eq!(vectorcraft_comfy::png_size(render).unwrap(), (400, 200));
    assert_eq!(mask.get_pixel(100, 100).0[0], 255, "inside the box is edited");
    assert_eq!(mask.get_pixel(10, 10).0[0], 0, "outside it is kept");
    // The box (painted with the default fill) doesn't show in the render: the artboard is clear there.
    let rendered = image::load_from_memory(render).unwrap().to_rgba8();
    assert_eq!(rendered.get_pixel(150, 120).0[3], 0, "the edit layer is left out of the render");
    assert!(rendered.get_pixel(70, 70).0[3] > 0, "the art under it is rendered");
    let wf = &st.queued[0];
    let prompt = wf["6"]["inputs"]["text"].as_str().unwrap();
    assert!(prompt.starts_with("flat poster") && prompt.contains("turn this into a cloud"), "{prompt}");
    assert_eq!(wf["13"]["inputs"]["seed"], 7);
    drop(st);
    // Placed on a new top layer, filling the artboard.
    let placed = &r["artboards"][0];
    assert_eq!(placed["regions"], 1);
    assert_eq!(layer_names(&s).len(), layers_before.len() + 1);
    let id = NodeId(placed["ids"][0].as_u64().unwrap());
    let b = run(&mut s, "document.inspect", json!({}));
    let top = &b["layers"][0];
    assert!(top["name"].as_str().unwrap().starts_with("ComfyUI Edit [krea_2_turbo]"), "{top}");
    let bounds = &top["children"][0]["bounds"];
    assert_eq!((bounds["x"].as_f64(), bounds["width"].as_f64(), bounds["height"].as_f64()), (Some(0.0), Some(200.0), Some(100.0)));
    assert_eq!(top["children"][0]["id"].as_u64(), Some(id.0));
    // One undo step takes it all back.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(layer_names(&s), layers_before);
}

#[test]
fn a_result_handed_in_is_placed_without_running_comfyui_again() {
    let fake = vectorcraft_comfy::fake::start("16").unwrap();
    let mut s = marked();
    let prepared = cmd::comfyui::ComfyRun::prepare(&mut s, &json!({"url": fake.url})).unwrap();
    assert_eq!(prepared.artboards(), 1);
    let generated = prepared.run(&|_| true).unwrap();
    assert_eq!(fake.state.lock().unwrap().queued.len(), 1);
    let params = prepared.params().clone();
    generated.hand_in(&mut s);
    run(&mut s, "comfyui.edit", params);
    assert_eq!(fake.state.lock().unwrap().queued.len(), 1, "the handed-in result is placed");
}

#[test]
fn nothing_to_edit_or_a_comfyui_failure_changes_nothing() {
    let fake = vectorcraft_comfy::fake::start("16").unwrap();
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let e = s.execute("comfyui.edit", &json!({"url": fake.url})).unwrap_err().to_string();
    assert!(e.contains("@ai-edit"), "{e}");

    let mut s = marked();
    let before = layer_names(&s);
    fake.state.lock().unwrap().refuse = Some("Value not in list: unet_name".into());
    let e = s.execute("comfyui.edit", &json!({"url": fake.url})).unwrap_err().to_string();
    assert!(e.contains("unet_name"), "{e}");
    assert_eq!(layer_names(&s), before);
}

#[test]
fn a_preset_of_ones_own_and_its_placeholders() {
    let fake = vectorcraft_comfy::fake::start("9").unwrap();
    let mut s = marked();
    let mine = json!({
        "workflow": {"1": {"class_type": "LoadImage", "inputs": {"image": ""}}, "2": {"class_type": "CLIPTextEncode", "inputs": {"text": ""}}, "9": {"class_type": "SaveImage", "inputs": {}}},
        "base_image_node": {"node": "1", "input": "image"}, "global_prompt_node": {"node": "2", "input": "text"}, "output_node": "9", "export_scale": 1
    });
    let r = run(&mut s, "comfyui.edit", json!({"url": fake.url, "preset": mine}));
    assert_eq!(r["preset"], "custom");
    let st = fake.state.lock().unwrap();
    assert_eq!(st.uploads.len(), 1, "no mask node: no mask is sent");
    assert_eq!(vectorcraft_comfy::png_size(&st.uploads[0].1).unwrap(), (200, 100));
    drop(st);
    let mut held = mine.clone();
    held["workflow"]["1"]["inputs"]["image"] = json!("REPLACE_ME");
    let e = s.execute("comfyui.edit", &json!({"url": fake.url, "preset": held})).unwrap_err().to_string();
    assert!(e.contains("placeholder"), "{e}");
}

#[test]
fn status_reports_an_unreachable_server_without_failing() {
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    drop(socket);
    let mut s = Session::new();
    assert_eq!(run(&mut s, "comfyui.status", json!({"url": url}))["reachable"], false);
    let fake = vectorcraft_comfy::fake::start("16").unwrap();
    assert_eq!(run(&mut s, "comfyui.status", json!({"url": fake.url}))["reachable"], true);
}
