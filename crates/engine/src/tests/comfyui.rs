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
    // The box (painted with the default fill) doesn't show in the render, and where the artboard
    // is clear the render is white, not transparent: ComfyUI drops alpha and it would come back black.
    let rendered = image::load_from_memory(render).unwrap().to_rgba8();
    assert_eq!(rendered.get_pixel(150, 120).0, [255, 255, 255, 255], "the edit layer is left out, clear is white");
    assert!(rendered.pixels().all(|p| p.0[3] == 255), "nothing in the render is transparent");
    assert!(rendered.pixels().any(|p| p.0[..3] != [255, 255, 255]), "the art under it is rendered");
    let wf = &st.queued[0];
    let prompt = wf["6"]["inputs"]["text"].as_str().unwrap();
    assert!(prompt.starts_with("turn this into a cloud") && prompt.contains("flat poster"), "{prompt}");
    assert_eq!(wf["13"]["inputs"]["seed"], 7);
    drop(st);
    // Placed on a new top layer, over the box and a little round it: not the whole artboard.
    let placed = &r["artboards"][0];
    assert_eq!(placed["regions"], 1);
    assert_eq!(layer_names(&s).len(), layers_before.len() + 1);
    let id = NodeId(placed["ids"][0].as_u64().unwrap());
    let b = run(&mut s, "document.inspect", json!({}));
    let top = &b["layers"][0];
    assert!(top["name"].as_str().unwrap().starts_with("ComfyUI Edit [krea_2_turbo]"), "{top}");
    let bounds = &top["children"][0]["bounds"];
    let (x, y, w, h) =
        (bounds["x"].as_f64().unwrap(), bounds["y"].as_f64().unwrap(), bounds["width"].as_f64().unwrap(), bounds["height"].as_f64().unwrap());
    assert!((0.0..=20.0).contains(&x) && (0.0..=30.0).contains(&y), "{bounds}");
    assert!((80.0..=110.0).contains(&(x + w)) && (70.0..=100.0).contains(&(y + h)), "{bounds}");
    assert!(w < 200.0 && h <= 100.0, "{bounds}");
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

#[test]
fn a_comment_boxes_the_selection_on_the_edit_layer_and_keeps_the_users_layer() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let art = run(&mut s, "shape.ellipse", json!({"x": 10, "y": 20, "width": 40, "height": 30}))["id"].as_u64().unwrap();
    let current = s.doc().unwrap().current_layer();
    let layers_before = layer_names(&s).len();
    let c = run(&mut s, "comfyui.comment", json!({"text": "  make it a sun  "}));
    assert_eq!(c["text"], "make it a sun");
    assert_eq!(c["rect"], json!([10.0, 20.0, 40.0, 30.0]), "the box covers the selection");
    assert_eq!(layer_names(&s).len(), layers_before + 1, "the @ai-edit layer is made");
    assert_eq!(layer_names(&s).last().map(String::as_str), Some("@ai-edit"), "on top");
    assert_eq!(s.doc().unwrap().current_layer(), current, "new art still goes to the user's layer");
    let sel: Vec<u64> = s.doc().unwrap().selection.in_paint_order(&s.doc().unwrap().doc).into_iter().map(|i| i.0).collect();
    assert_eq!(sel, vec![art], "the selection is kept");
    // A second comment goes on the same layer; both are listed with their text.
    run(&mut s, "comfyui.comment", json!({"text": "sky", "rect": [0, 0, 200, 10]}));
    assert_eq!(layer_names(&s).len(), layers_before + 1);
    let list = run(&mut s, "comfyui.comments", json!({}));
    let texts: Vec<&str> = list["comments"].as_array().unwrap().iter().map(|c| c["text"].as_str().unwrap()).collect();
    assert_eq!(texts.len(), 2);
    assert!(texts.contains(&"make it a sun") && texts.contains(&"sky"), "{texts:?}");
    // Each comment is one undo step.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(run(&mut s, "comfyui.comments", json!({}))["comments"].as_array().unwrap().len(), 1);
}

#[test]
fn a_comment_needs_text_and_an_area() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    assert!(s.execute("comfyui.comment", &json!({"text": "x"})).unwrap_err().to_string().contains("select"));
    assert!(s.execute("comfyui.comment", &json!({"text": " ", "rect": [0, 0, 5, 5]})).unwrap_err().to_string().contains("text"));
    assert!(s.execute("comfyui.comment", &json!({"text": "x", "rect": [0, 0, 0, 5]})).is_err());
}

#[test]
fn comments_drive_an_ideogram_edit() {
    let fake = vectorcraft_comfy::fake::start("20").unwrap();
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    run(&mut s, "comfyui.comment", json!({"text": "a red kite", "rect": [20, 20, 40, 40]}));
    let r = run(&mut s, "comfyui.edit", json!({"url": fake.url, "preset": "ideogram_4_6", "seed": 9}));
    assert_eq!(r["preset"], "ideogram_4_6");
    let st = fake.state.lock().unwrap();
    let wf = &st.queued[0];
    assert_eq!(wf["13"]["inputs"]["noise_seed"], 9, "RandomNoise takes the seed");
    assert!(wf["22"]["inputs"]["value"].as_str().unwrap().contains("a red kite"));
    assert_eq!(wf["24"]["inputs"]["switch"], false, "Magic Prompt is off unless asked for");
    assert_eq!(st.uploads.len(), 2, "the render and the mask Snapback keeps the edit inside");
}

/// Two comments 100 pt apart on one artboard.
fn two_comments() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 300, "height": 100}));
    run(&mut s, "comfyui.comment", json!({"text": "a sun", "rect": [10, 10, 30, 30]}));
    run(&mut s, "comfyui.comment", json!({"text": "a boat", "rect": [250, 60, 30, 30]}));
    s
}

#[test]
fn the_whole_image_is_one_generation_with_every_comment_and_their_union_mask() {
    let fake = vectorcraft_comfy::fake::start("16").unwrap();
    let mut s = two_comments();
    let r = run(&mut s, "comfyui.edit", json!({"url": fake.url, "scale": 1}));
    let st = fake.state.lock().unwrap();
    assert_eq!(st.queued.len(), 1, "one /prompt");
    let prompt = st.queued[0]["6"]["inputs"]["text"].as_str().unwrap();
    assert!(prompt.contains("top left area: a sun") && prompt.contains("bottom right area: a boat"), "{prompt}");
    let mask = image::load_from_memory(&st.uploads[1].1).unwrap().to_luma8();
    assert_eq!(mask.dimensions(), (300, 100));
    assert_eq!(mask.get_pixel(25, 25).0[0], 255);
    assert_eq!(mask.get_pixel(265, 75).0[0], 255);
    assert_eq!(mask.get_pixel(150, 50).0[0], 0);
    drop(st);
    assert_eq!(r["artboards"].as_array().unwrap().len(), 1);
    assert_eq!(r["artboards"][0]["regions"], 2);
}

#[test]
fn per_area_is_one_generation_per_box_placed_over_it() {
    let fake = vectorcraft_comfy::fake::start("16").unwrap();
    let mut s = two_comments();
    let r = run(&mut s, "comfyui.edit", json!({"url": fake.url, "scale": 1, "mode": "areas"}));
    let st = fake.state.lock().unwrap();
    assert_eq!(st.queued.len(), 2, "one /prompt per box");
    let first = image::load_from_memory(&st.uploads[0].1).unwrap();
    assert!(first.width() < 300, "the render is the box with some context, not the artboard");
    let mut prompts: Vec<&str> = st.queued.iter().map(|w| w["6"]["inputs"]["text"].as_str().unwrap()).collect();
    prompts.sort_unstable();
    assert_eq!(prompts, vec!["a boat", "a sun"], "each run asks only for its own box");
    drop(st);
    let placed = r["artboards"].as_array().unwrap();
    assert_eq!(placed.len(), 2);
    let b = run(&mut s, "document.inspect", json!({}));
    for layer in b["layers"].as_array().unwrap().iter().take(2) {
        let bounds = &layer["children"][0]["bounds"];
        assert!(bounds["width"].as_f64().unwrap() < 60.0, "{bounds}");
    }
    assert!(s.execute("comfyui.edit", &json!({"url": fake.url, "mode": "tiles"})).unwrap_err().to_string().contains("mode"));
}

fn red_png() -> String {
    use image::ImageEncoder as _;
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
    let mut out = vec![];
    image::codecs::png::PngEncoder::new(&mut out).write_image(img.as_raw(), 4, 4, image::ExtendedColorType::Rgba8).unwrap();
    vectorcraft_format::base64_encode(&out)
}

#[test]
fn references_reach_ideogram_and_krea_refuses_them() {
    let fake = vectorcraft_comfy::fake::start("20").unwrap();
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let art = run(&mut s, "shape.ellipse", json!({"x": 120, "y": 10, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    run(&mut s, "comfyui.comment", json!({"text": "a kite like the reference", "rect": [20, 20, 40, 40]}));
    let refs = json!([art, {"dataBase64": red_png()}]);
    run(&mut s, "comfyui.edit", json!({"url": fake.url, "preset": "ideogram_4_6", "references": refs, "magicPrompt": true}));
    let st = fake.state.lock().unwrap();
    let names: Vec<&str> = st.uploads.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.contains(&"vc_ref_1.png") && names.contains(&"vc_ref_2.png"), "{names:?}");
    let wf = &st.queued[0];
    assert_eq!(wf["10"]["inputs"]["images.image1"][0], "vc_ref1_grid");
    assert_eq!(wf["10"]["inputs"]["images.image2"][0], "vc_ref2_grid");
    assert_eq!(wf["23"]["inputs"]["images.image2"][0], "vc_ref1_grid");
    assert_eq!(wf["24"]["inputs"]["switch"], true);
    drop(st);
    let e = s.execute("comfyui.edit", &json!({"url": fake.url, "references": [art]})).unwrap_err().to_string();
    assert!(e.contains("reference"), "{e}");
    let e = s.execute("comfyui.edit", &json!({"url": fake.url, "magicPrompt": true})).unwrap_err().to_string();
    assert!(e.contains("Magic Prompt") || e.contains("magicPrompt"), "{e}");
}

#[test]
fn style_presets_list_and_phrase_the_prompt() {
    let mut s = Session::new();
    let all = run(&mut s, "comfyui.stylePresets", json!({}));
    let ids: Vec<&str> = all["styles"].as_array().unwrap().iter().map(|v| v["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&"flat_vector") && ids.contains(&"remove"), "{ids:?}");
    let fake = vectorcraft_comfy::fake::start("16").unwrap();
    let mut s = marked();
    run(&mut s, "comfyui.edit", json!({"url": fake.url, "style": ["flat_vector"]}));
    let st = fake.state.lock().unwrap();
    let prompt = st.queued[0]["6"]["inputs"]["text"].as_str().unwrap().to_lowercase();
    assert!(prompt.contains("vector"), "{prompt}");
    drop(st);
    assert!(s.execute("comfyui.edit", &json!({"url": fake.url, "style": ["nope"]})).is_err());
}

#[test]
fn edit_selection_edits_the_selections_area_without_a_comment_box() {
    let fake = vectorcraft_comfy::fake::start("16").unwrap();
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    run(&mut s, "shape.ellipse", json!({"x": 40, "y": 20, "width": 40, "height": 30}));
    let layers_before = layer_names(&s).len();
    let r = run(&mut s, "comfyui.editSelection", json!({"url": fake.url, "prompt": "a lemon", "padding": 5, "scale": 1}));
    assert_eq!(r["artboards"][0]["regions"], 1);
    assert_eq!(layer_names(&s).len(), layers_before + 1, "only the result's layer: no @ai-edit layer");
    let st = fake.state.lock().unwrap();
    assert!(st.queued[0]["6"]["inputs"]["text"].as_str().unwrap().contains("a lemon"));
    let mask = image::load_from_memory(&st.uploads[1].1).unwrap().to_luma8();
    assert!(mask.get_pixel(38, 18).0[0] > 100, "the padding is edited too");
    assert_eq!(mask.get_pixel(25, 10).0[0], 0, "beyond it is kept");
    assert_eq!(mask.get_pixel(150, 80).0[0], 0);
    drop(st);
    run(&mut s, "select.set", json!({"ids": []}));
    assert!(s.execute("comfyui.editSelection", &json!({"url": fake.url, "prompt": "x"})).unwrap_err().to_string().contains("select"));
}

/// The Ideogram caption the run sent (node 22's text), parsed.
fn sent_caption(fake: &vectorcraft_comfy::fake::Fake, n: usize) -> Value {
    let st = fake.state.lock().unwrap();
    serde_json::from_str(st.queued[n]["22"]["inputs"]["value"].as_str().unwrap()).unwrap()
}

fn captioned(fake: &vectorcraft_comfy::fake::Fake) -> Value {
    json!({"url": fake.url, "preset": "ideogram_4_6", "scale": 1, "expansion": "local", "captionFormat": "layout", "captioner": {"url": fake.url, "model": "qwen", "freeComfy": false}})
}

#[test]
fn the_layout_caption_has_our_boxes_where_the_shapes_are_and_drops_the_models() {
    let fake = vectorcraft_comfy::fake::start("20").unwrap();
    // The model "places" everything over the whole image: those boxes must not reach Ideogram.
    fake.state.lock().unwrap().caption = Some(
        json!({"high_level_description": "Sky.", "elements": {"e1": {"desc": "A red kite.", "bbox": [0, 0, 1000, 1000]}, "e2": "A yellow sun."},
               "compositional_deconstruction": {"elements": [{"type": "obj", "bbox": [500, 500, 600, 600], "desc": "x"}]}})
        .to_string(),
    );
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 200}));
    run(&mut s, "shape.ellipse", json!({"x": 300, "y": 140, "width": 80, "height": 50}));
    run(&mut s, "comfyui.comment", json!({"text": "a red kite", "rect": [10, 10, 60, 40]}));
    let r = run(&mut s, "comfyui.edit", captioned(&fake));
    let c = sent_caption(&fake, 0);
    let els = c["compositional_deconstruction"]["elements"].as_array().unwrap();
    assert_eq!(els.len(), 2, "{c}");
    let b = |i: usize| -> Vec<u64> { els[i]["bbox"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect() };
    // [y_min, x_min, y_max, x_max] on 0–1000: the kite area at the top left, 10..50 pt down, 10..70 across.
    assert_eq!(b(0), vec![50, 25, 250, 175], "{c}");
    assert_eq!(els[0]["desc"], "A red kite.");
    // The ellipse at the bottom right: 140..190 down of 200, 300..380 across of 400.
    assert_eq!(b(1), vec![700, 750, 950, 950], "{c}");
    assert!(r["artboards"][0]["caption"].as_str().unwrap().contains("[50,25,250,175]"));
    // The model got no numbers: only ids and places in words.
    let st = fake.state.lock().unwrap();
    let text = st.chats[0]["messages"][1]["content"].as_array().unwrap().last().unwrap()["text"].as_str().unwrap().to_string();
    assert!(text.contains("e1: the area to change, top left") && text.contains("e2: an existing Ellipse"), "{text}");
}

#[test]
fn per_area_boxes_are_in_the_cropped_frame_and_the_scale_changes_none() {
    let boxes = |mode: &str, scale: u32| -> Vec<Value> {
        let fake = vectorcraft_comfy::fake::start("20").unwrap();
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 1000, "height": 1000}));
        run(&mut s, "comfyui.comment", json!({"text": "a boat", "rect": [800, 800, 100, 100]}));
        let mut p = captioned(&fake);
        p["mode"] = json!(mode);
        p["scale"] = json!(scale);
        run(&mut s, "comfyui.edit", p);
        sent_caption(&fake, 0)["compositional_deconstruction"]["elements"].as_array().unwrap().iter().map(|e| e["bbox"].clone()).collect()
    };
    assert_eq!(boxes("whole", 1), vec![json!([800, 800, 900, 900])]);
    assert_eq!(boxes("whole", 2), boxes("whole", 1), "the export scale changes no box");
    // Per area the frame is the box with 64 pt round it (clipped to the artboard): 736..964.
    let b = boxes("areas", 1);
    let n: Vec<u64> = b[0].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    assert!(n[0] > 250 && n[0] < 300 && n[2] > 700 && n[2] < 750, "the box sits in the middle of its own frame: {n:?}");
}

#[test]
fn a_failed_caption_still_sends_our_boxes_and_the_instruction() {
    let fake = vectorcraft_comfy::fake::start("20").unwrap();
    fake.state.lock().unwrap().caption = Some("not json at all".into());
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    run(&mut s, "comfyui.comment", json!({"text": "a moon", "rect": [150, 10, 40, 30]}));
    let r = run(&mut s, "comfyui.edit", captioned(&fake));
    assert!(r["captionWarning"].as_str().unwrap().contains("not JSON"), "{r}");
    let c = sent_caption(&fake, 0);
    assert_eq!(c["compositional_deconstruction"]["elements"][0]["bbox"], json!([100, 750, 400, 950]));
    assert!(c["high_level_description"].as_str().unwrap().contains("a moon"), "{c}");
    assert_eq!(fake.state.lock().unwrap().calls.last().map(String::as_str), Some("/v1/memory/release"));
}

#[test]
fn the_boxes_overlay_saves_the_sent_image_with_its_boxes() {
    let fake = vectorcraft_comfy::fake::start("20").unwrap();
    let dir = std::env::temp_dir().join(format!("vc-boxes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    run(&mut s, "comfyui.comment", json!({"text": "a moon", "rect": [150, 10, 40, 30]}));
    let mut p = captioned(&fake);
    p["boxesOverlay"] = json!(dir.to_string_lossy());
    run(&mut s, "comfyui.edit", p);
    let drawn = image::open(dir.join("ab_1_boxes.png")).unwrap().to_rgba8();
    assert_eq!(drawn.get_pixel(150, 25).0, [230, 0, 126, 255], "the box's left edge");
    assert!(dir.join("ab_1_sent.png").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_models_small_colour_drift_lets_the_artwork_show_through() {
    use cmd::comfyui::changed;
    assert_eq!(changed([159, 211, 240, 255], [165, 216, 244, 255]), 0, "a lighter background is not a change");
    assert_eq!(changed([159, 211, 240, 255], [230, 69, 123, 255]), 255, "a pink petal is");
    assert!(changed([100, 100, 100, 255], [115, 100, 100, 255]) > 0);
}

#[test]
fn an_edit_gets_ideograms_instruction_caption_with_references_named_in_slot_order() {
    let fake = vectorcraft_comfy::fake::start("20").unwrap();
    fake.state.lock().unwrap().caption = Some(
        json!({"instruction_caption": {"high_level_instruction": "Image 1 with a sale banner.", "content_change_instructions": [{"type": "object_add", "desc": "Add the word Sale in red to the banner from image 1."}]}})
            .to_string(),
    );
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let leaf = run(&mut s, "shape.ellipse", json!({"x": 150, "y": 60, "width": 30, "height": 30}))["id"].as_u64().unwrap();
    run(&mut s, "comfyui.comment", json!({"text": "add the word SALE in bold red letters", "rect": [10, 10, 100, 30]}));
    let mut p = captioned(&fake);
    p.as_object_mut().unwrap().remove("captionFormat");
    p["references"] = json!([leaf, {"dataBase64": red_png(), "name": "the red swatch"}]);
    run(&mut s, "comfyui.edit", p);
    let st = fake.state.lock().unwrap();
    let text = st.chats[0]["messages"][1]["content"].as_array().unwrap().last().unwrap()["text"].as_str().unwrap().to_string();
    let (two, three) = (
        text.find("Image 2 is a reference: the ellipse #").unwrap_or(usize::MAX),
        text.find("Image 3 is a reference: the red swatch.").unwrap_or(usize::MAX),
    );
    assert!(two < three && three < usize::MAX, "references named in the order they are sent: {text}");
    let wf = &st.queued[0];
    assert_eq!(wf["10"]["inputs"]["images.image1"][0], "vc_ref1_grid", "the first reference is image 2: right after the render");
    let c = wf["22"]["inputs"]["value"].as_str().unwrap();
    let keys = [
        "instruction_caption",
        "high_level_instruction",
        "content_change_instructions",
        "content_that_stay_the_same",
        "style_change_instructions",
        "style_that_stay_the_same",
    ];
    let at: Vec<usize> = keys.iter().map(|k| c.find(&format!("\"{k}\"")).unwrap_or_else(|| panic!("{k} in {c}"))).collect();
    assert!(at.windows(2).all(|w| w[0] < w[1]), "the five keys, in Ideogram's order: {c}");
    assert!(!c.contains("bbox"), "an instruction caption has no boxes: {c}");
    assert!(c.contains("\\\"SALE\\\""), "the word asked for, quoted as asked: {c}");
}

#[test]
fn a_plain_ideogram_prompt_says_what_stays_and_a_too_wide_image_is_refused() {
    let fake = vectorcraft_comfy::fake::start("20").unwrap();
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    run(&mut s, "comfyui.comment", json!({"text": "a kite", "rect": [10, 10, 40, 30]}));
    run(&mut s, "comfyui.edit", json!({"url": fake.url, "preset": "ideogram_4_6"}));
    let prompt = fake.state.lock().unwrap().queued[0]["22"]["inputs"]["value"].as_str().unwrap().to_string();
    assert!(prompt.contains("a kite") && prompt.ends_with("Everything else in image 1 stays the same."), "{prompt}");
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 1400, "height": 100}));
    run(&mut s, "comfyui.comment", json!({"text": "a kite", "rect": [10, 10, 40, 30]}));
    let e = s.execute("comfyui.edit", &json!({"url": fake.url, "preset": "ideogram_4_6"})).unwrap_err().to_string();
    assert!(e.contains("6:1"), "{e}");
}
