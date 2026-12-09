//! The ComfyUI client against a stand-in server (`vectorcraft_comfy::fake`).

use std::time::Duration;

use serde_json::{Map, json};
use vectorcraft_comfy::Error;
use vectorcraft_comfy::client::{Client, Stage};
use vectorcraft_comfy::fake;

fn workflow() -> Map<String, serde_json::Value> {
    json!({"16": {"class_type": "SaveImage", "inputs": {}}}).as_object().cloned().unwrap_or_default()
}

#[test]
fn a_run_is_waited_for_until_history_has_its_outputs() {
    let f = fake::start("16").unwrap();
    f.state.lock().unwrap().polls_before_done = 3;
    let c = Client::new(&f.url);
    let png = image_png(30, 20);
    let name = c.upload_image(&png, "vc ab/1.png").unwrap();
    assert_eq!(name, "vcab1.png", "the file name keeps only safe characters");
    let id = c.queue(&workflow()).unwrap();
    let images = c.wait(&id, "16", Duration::from_secs(10), Duration::from_millis(1), &|_| true).unwrap();
    let bytes = c.view(&images[0]).unwrap();
    assert_eq!(vectorcraft_comfy::png_size(&bytes).unwrap(), (30, 20));
    assert_eq!(f.state.lock().unwrap().uploads[0].1, png, "the upload arrives intact");
}

#[test]
fn a_refused_workflow_gives_comfyuis_reasons() {
    let f = fake::start("16").unwrap();
    f.state.lock().unwrap().refuse = Some("Value not in list: unet_name".into());
    let e = Client::new(&f.url).queue(&workflow()).unwrap_err().to_string();
    assert!(e.contains("unet_name") && e.contains("UNETLoader"), "{e}");
}

#[test]
fn a_failed_run_names_its_node() {
    let f = fake::start("16").unwrap();
    f.state.lock().unwrap().fail = Some("out of memory".into());
    let c = Client::new(&f.url);
    let id = c.queue(&workflow()).unwrap();
    let e = c.wait(&id, "16", Duration::from_secs(10), Duration::from_millis(1), &|_| true).unwrap_err().to_string();
    assert!(e.contains("KSampler") && e.contains("out of memory"), "{e}");
}

#[test]
fn stopping_a_run_interrupts_comfyui() {
    let f = fake::start("16").unwrap();
    f.state.lock().unwrap().polls_before_done = usize::MAX;
    let c = Client::new(&f.url);
    let id = c.queue(&workflow()).unwrap();
    let e = c.wait(&id, "16", Duration::from_secs(10), Duration::from_millis(1), &|_: Stage| false).unwrap_err();
    assert!(matches!(e, Error::Cancelled));
    assert!(f.state.lock().unwrap().interrupts() > 0);
}

#[test]
fn an_unreachable_server_says_where_it_looked() {
    // A port bound but not listening refuses connections.
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    drop(socket);
    let e = Client::new(&url).system_stats().unwrap_err();
    assert!(matches!(e, Error::Unreachable { .. }) && e.to_string().contains(&url), "{e}");
}

fn image_png(w: u32, h: u32) -> Vec<u8> {
    use image::ImageEncoder;
    let img = image::RgbaImage::new(w, h);
    let mut out = vec![];
    image::codecs::png::PngEncoder::new(&mut out).write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8).ok();
    out
}
