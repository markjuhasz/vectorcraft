//! A stand-in ComfyUI server for tests (feature `fake-server`): it answers the endpoints
//! [`crate::client::Client`] uses, records what it was sent, and "runs" a workflow by answering
//! with a solid image the size of the last image uploaded.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use image::{ImageEncoder, Rgba, RgbaImage};
use serde_json::{Map, Value, json};

/// What the fake server was sent, and how it answers.
#[derive(Default)]
pub struct State {
    /// `(filename, bytes)` of each upload.
    pub uploads: Vec<(String, Vec<u8>)>,
    /// Each workflow queued.
    pub queued: Vec<Map<String, Value>>,
    /// How many `/history` polls answer "not yet" before the run is done.
    pub polls_before_done: usize,
    /// When set, `/prompt` refuses every workflow with this node error message.
    pub refuse: Option<String>,
    /// When set, the run fails in a node with this message.
    pub fail: Option<String>,
    /// The output node the history names.
    pub output_node: String,
    /// The captioner's side (an OpenAI-style server, like Splash): each chat request sent.
    pub chats: Vec<Value>,
    /// The caption's text the chat answers with; `None` answers a small valid edit caption.
    pub caption: Option<String>,
    /// When set, the chat request fails with HTTP 500.
    pub caption_fails: bool,
    /// The calls made to `/free`, `/v1/chat/completions` and `/v1/memory/release`, in order.
    pub calls: Vec<String>,
    polls: usize,
    interrupts: usize,
}

impl State {
    /// How many times `/interrupt` was called.
    pub fn interrupts(&self) -> usize {
        self.interrupts
    }
}

/// A running fake server; it stops with the test process.
pub struct Fake {
    pub url: String,
    pub state: Arc<Mutex<State>>,
}

/// Starts a fake server on a free loopback port whose runs answer through `output_node`.
pub fn start(output_node: &str) -> std::io::Result<Fake> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}", listener.local_addr()?);
    let state = Arc::new(Mutex::new(State { output_node: output_node.into(), ..State::default() }));
    let shared = Arc::clone(&state);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let st = Arc::clone(&shared);
            std::thread::spawn(move || serve(stream, &st));
        }
    });
    Ok(Fake { url, state })
}

fn serve(stream: TcpStream, st: &Mutex<State>) {
    let Ok(mut write) = stream.try_clone() else { return };
    let mut r = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut parts = line.split_whitespace();
        let (method, target) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
        let mut length = 0usize;
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).unwrap_or(0) == 0 {
                return;
            }
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':')
                && k.eq_ignore_ascii_case("content-length")
            {
                length = v.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0; length];
        if r.read_exact(&mut body).is_err() {
            return;
        }
        let (status, reply) = route(&method, &target, &body, st);
        let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\n\r\n", reply.len());
        if write.write_all(head.as_bytes()).and_then(|()| write.write_all(&reply)).is_err() {
            return;
        }
    }
}

fn json_reply(status: u16, v: &Value) -> (u16, Vec<u8>) {
    (status, v.to_string().into_bytes())
}

fn route(method: &str, target: &str, body: &[u8], st: &Mutex<State>) -> (u16, Vec<u8>) {
    let Ok(mut st) = st.lock() else { return (500, vec![]) };
    let path = target.split('?').next().unwrap_or("");
    match (method, path) {
        ("GET", "/system_stats") => json_reply(200, &json!({ "system": { "comfyui_version": "fake" } })),
        ("POST", "/upload/image") => {
            let (name, data) = upload_part(body);
            st.uploads.push((name.clone(), data));
            json_reply(200, &json!({ "name": name, "subfolder": "", "type": "input" }))
        }
        ("POST", "/prompt") => {
            if let Some(msg) = &st.refuse {
                return json_reply(
                    400,
                    &json!({ "error": { "message": "Prompt outputs failed validation" }, "node_errors": { "1": { "class_type": "UNETLoader", "errors": [{ "message": msg, "details": "" }] } } }),
                );
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            st.queued.push(v.get("prompt").and_then(Value::as_object).cloned().unwrap_or_default());
            st.polls = 0;
            json_reply(200, &json!({ "prompt_id": format!("p{}", st.queued.len()), "number": 0 }))
        }
        ("GET", p) if p.starts_with("/history/") => {
            let id = p.trim_start_matches("/history/").to_string();
            st.polls += 1;
            if st.polls <= st.polls_before_done {
                return json_reply(200, &json!({}));
            }
            if let Some(msg) = &st.fail {
                let failed = json!(["execution_error", { "node_id": "13", "node_type": "KSampler", "exception_message": msg }]);
                return json_reply(
                    200,
                    &json!({ id: { "status": { "status_str": "error", "completed": false, "messages": [failed] }, "outputs": {} } }),
                );
            }
            let node = st.output_node.clone();
            json_reply(
                200,
                &json!({ id: { "status": { "status_str": "success", "completed": true, "messages": [] }, "outputs": { node: { "images": [{ "filename": "out.png", "subfolder": "", "type": "output" }] } } } }),
            )
        }
        ("GET", "/view") => (200, result_png(&st)),
        ("POST", "/free") | ("POST", "/v1/memory/release") => {
            st.calls.push(path.to_string());
            json_reply(200, &json!({}))
        }
        ("POST", "/v1/chat/completions") => {
            st.calls.push(path.to_string());
            st.chats.push(serde_json::from_slice(body).unwrap_or(Value::Null));
            if st.caption_fails {
                return json_reply(500, &json!({ "error": { "message": "model failed to load" } }));
            }
            let text = st.caption.clone().unwrap_or_else(|| {
                json!({ "instruction_caption": { "high_level_instruction": "Change the marked area; keep the rest.", "content_change_instructions": [], "content_that_stay_the_same": [] } })
                    .to_string()
            });
            json_reply(200, &json!({ "choices": [{ "message": { "role": "assistant", "content": text } }], "usage": { "completion_tokens": 42 } }))
        }
        ("POST", "/interrupt") => {
            st.interrupts += 1;
            json_reply(200, &json!({}))
        }
        _ => (404, b"not found".to_vec()),
    }
}

/// The file name and bytes of the `image` part of a multipart body.
fn upload_part(body: &[u8]) -> (String, Vec<u8>) {
    let find =
        |hay: &[u8], needle: &[u8], from: usize| hay.get(from..).and_then(|h| h.windows(needle.len()).position(|w| w == needle)).map(|i| i + from);
    let name = find(body, b"filename=\"", 0)
        .and_then(|s| {
            let s = s + 10;
            find(body, b"\"", s).and_then(|e| body.get(s..e)).map(|n| String::from_utf8_lossy(n).into_owned())
        })
        .unwrap_or_default();
    let data = find(body, b"\r\n\r\n", 0)
        .and_then(|s| {
            let s = s + 4;
            find(body, b"\r\n--", s).and_then(|e| body.get(s..e)).map(<[u8]>::to_vec)
        })
        .unwrap_or_default();
    (name, data)
}

/// A solid green PNG the size of the first image uploaded for this run (the render).
fn result_png(st: &State) -> Vec<u8> {
    let render = st.uploads.iter().rev().find(|(n, _)| !n.contains("mask"));
    let (w, h) = render.and_then(|(_, b)| crate::png_size(b).ok()).unwrap_or((8, 8));
    let img = RgbaImage::from_pixel(w, h, Rgba([0, 200, 0, 255]));
    let mut out = vec![];
    let _ = image::codecs::png::PngEncoder::new(&mut out).write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8);
    out
}
