//! The local captioner: an OpenAI-style chat server (such as Splash running a Qwen model) writes
//! the words of the JSON caption Ideogram 4.6 reads, in seconds instead of the minutes the
//! in-graph Magic Prompt node takes.
//!
//! A caption is one round trip: optionally ask ComfyUI to free its memory (`POST /free`), send
//! `POST /v1/chat/completions` (the server loads its model on demand), then always ask the server
//! to unload it again (`POST /v1/memory/release`), on success, failure and cancel alike, so
//! ComfyUI gets the memory back. The server itself keeps running: it is never started or stopped
//! here.
//!
//! The model never places anything. It gets the elements VectorCraft found, each with its id and
//! its place in words ([`crate::layout`]), and writes descriptions keyed by id; the caption is
//! then assembled here with VectorCraft's own boxes ([`Format::Layout`]), or as an edit
//! instruction with places in words only ([`Format::Edit`]), its keys in Ideogram's order.

use std::sync::mpsc;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use crate::layout::{Element, Kind, element_list, place_words};
use crate::{Error, Result};

/// The instructions for a layout caption (written for VectorCraft; see ASSETS.md).
pub const LAYOUT_PROMPT: &str = include_str!("../caption_layout_prompt.md");

/// The instructions for an edit caption (written for VectorCraft; see ASSETS.md).
pub const EDIT_PROMPT: &str = include_str!("../caption_edit_prompt.md");

/// How long a caption may take, the model's load included.
const CHAT_TIMEOUT: Duration = Duration::from_secs(600);

/// The most bytes read from the captioner's reply.
const MAX_REPLY: u64 = 16 * 1024 * 1024;

/// Where and how to caption.
#[derive(Clone, Debug, PartialEq)]
pub struct Captioner {
    /// The chat server's address, e.g. `http://127.0.0.1:18000`.
    pub url: String,
    /// The model id the server runs.
    pub model: String,
    /// Ask ComfyUI to unload its models first, so both fit in memory.
    pub free_comfy: bool,
}

/// The caption's form.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// Ideogram's edit instruction (`instruction_caption`), the caption its guide gives for any run
    /// with reference images, an edit included: places in words, no boxes.
    #[default]
    Edit,
    /// Ideogram's text-to-image caption of the edited image, every element with VectorCraft's box.
    /// Not the guide's caption for an edit: kept to compare with.
    Layout,
}

/// What to caption.
pub struct Request<'a> {
    /// The user's instruction(s), with where each area is.
    pub instruction: &'a str,
    /// The render sent to ComfyUI, as base64 PNG: image 1.
    pub render_b64: &'a str,
    pub references_b64: &'a [String],
    /// What each reference is, in order (image 2, image 3…).
    pub reference_names: &'a [String],
    /// The elements of the render, with their boxes in its frame.
    pub elements: &'a [Element],
    pub format: Format,
}

/// What the captioner is doing, for progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    FreeingComfy,
    /// Waiting for the caption; the seconds since it was asked for.
    Writing(u64),
    Releasing,
}

fn agent(timeout: Duration) -> ureq::Agent {
    let config = ureq::Agent::config_builder().timeout_global(Some(timeout)).http_status_as_error(false).build();
    ureq::Agent::new_with_config(config)
}

fn post(agent: &ureq::Agent, url: &str, body: &Value) -> Result<(u16, Vec<u8>)> {
    let unreachable = |e: &dyn std::fmt::Display| Error::Unreachable { url: url.to_string(), message: e.to_string() };
    let mut r = agent.post(url).header("Content-Type", "application/json").send(body.to_string()).map_err(|e| unreachable(&e))?;
    let status = r.status().as_u16();
    let bytes = r.body_mut().with_config().limit(MAX_REPLY).read_to_vec().map_err(|e| unreachable(&e))?;
    Ok((status, bytes))
}

/// The chat request: the render as image 1, the references after it, then the instruction and
/// the list of elements with their ids and places.
pub fn chat_body(model: &str, req: &Request<'_>) -> Value {
    let image = |b64: &str| json!({ "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{b64}") } });
    let mut content = vec![image(req.render_b64)];
    content.extend(req.references_b64.iter().map(|b| image(b)));
    let refs: String = (0..req.references_b64.len())
        .map(|i| {
            let name = req.reference_names.get(i).map_or("a reference image", String::as_str);
            format!("Image {} is a reference: {name}.\n", i + 2)
        })
        .collect();
    let text = format!("{refs}Edit request for image 1:\n{}\n\nThe elements of image 1:\n{}", req.instruction.trim(), element_list(req.elements));
    content.push(json!({ "type": "text", "text": text }));
    let system = match req.format {
        Format::Layout => LAYOUT_PROMPT,
        Format::Edit => EDIT_PROMPT,
    };
    json!({
        "model": model,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": content },
        ],
        "temperature": 0.4,
        "response_format": { "type": "json_object" },
        "reasoning_effort": "none",
    })
}

/// The JSON object the model wrote in a chat reply (a code fence round it is taken off).
pub fn described(reply: &[u8]) -> Result<Value> {
    let v: Value = serde_json::from_slice(reply).map_err(|e| Error::Server(format!("captioner sent a reply that is not JSON: {e}")))?;
    let text =
        v.pointer("/choices/0/message/content").and_then(Value::as_str).ok_or_else(|| Error::Server("captioner's reply holds no message".into()))?;
    let text = text.trim();
    let text = text.strip_prefix("```json").or_else(|| text.strip_prefix("```")).map_or(text, |t| t.trim_end().trim_end_matches("```")).trim();
    let d: Value = serde_json::from_str(text).map_err(|e| Error::Server(format!("captioner wrote a caption that is not JSON: {e}")))?;
    if !d.is_object() {
        return Err(Error::Server("captioner wrote JSON that is not an object".into()));
    }
    Ok(d)
}

#[derive(Serialize)]
struct Item {
    #[serde(rename = "type")]
    kind: String,
    desc: String,
}

#[derive(Serialize)]
struct Instruction {
    high_level_instruction: String,
    content_change_instructions: Vec<Item>,
    content_that_stay_the_same: Vec<Item>,
    style_change_instructions: Vec<Item>,
    style_that_stay_the_same: Vec<Item>,
}

#[derive(Serialize)]
struct EditCaption {
    instruction_caption: Instruction,
}

/// The most characters a caption may have: Ideogram reads at most 2048 text tokens.
const MAX_CAPTION_CHARS: usize = 6000;

/// The exact words the instruction asks to write: each "quoted" part, and a word in capitals
/// that follows "word", "words", "text", "saying", "reads" or "lettering".
pub fn quoted_text(instruction: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for (open, close) in [('"', '"'), ('“', '”')] {
        let mut rest = instruction;
        while let Some(i) = rest.find(open) {
            let after = &rest[i + open.len_utf8()..];
            let Some(j) = after.find(close) else { break };
            let t = after[..j].trim();
            if !t.is_empty() && !out.iter().any(|o| o == t) {
                out.push(t.to_string());
            }
            rest = &after[j + close.len_utf8()..];
        }
    }
    let words: Vec<&str> = instruction.split_whitespace().collect();
    for pair in words.windows(2) {
        let cue = pair[0].trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
        let w = pair[1].trim_matches(|c: char| !c.is_alphanumeric());
        if matches!(cue.as_str(), "word" | "words" | "text" | "saying" | "reads" | "lettering")
            && w.chars().count() >= 2
            && w.chars().all(|c| !c.is_lowercase())
            && w.chars().any(char::is_alphabetic)
            && !out.iter().any(|o| o == w)
        {
            out.push(w.to_string());
        }
    }
    out
}

/// An edit caption from what the model wrote (`None`: it failed) and the elements: the keys in
/// Ideogram's order, each area to change named where it is when the model left it out.
pub fn assemble_edit(described: Option<&Value>, elements: &[Element], instruction: &str) -> String {
    let d = described.map(|d| d.get("instruction_caption").unwrap_or(d));
    let items = |key: &str| -> Vec<Item> {
        d.and_then(|d| d.get(key))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|i| {
                let desc = i.get("desc").and_then(Value::as_str)?.trim().to_string();
                let kind = i.get("type").and_then(Value::as_str).unwrap_or("object_reference:object_modify").to_string();
                (!desc.is_empty()).then_some(Item { kind, desc })
            })
            .collect()
    };
    let mut change = items("content_change_instructions");
    if change.is_empty() {
        change = elements
            .iter()
            .filter_map(|e| match &e.kind {
                Kind::Edit { instruction } => Some(Item {
                    kind: "object_reference:object_modify".into(),
                    desc: format!("In the {} area of image 1: {instruction}", place_words(&e.bbox)),
                }),
                Kind::Kept { .. } => None,
            })
            .collect();
    }
    // The exact words asked for reach Ideogram as asked, quoted: a model may reword or recase them.
    for t in quoted_text(instruction) {
        let quoted = format!("\"{t}\"");
        if !change.iter().any(|c| c.desc.contains(&quoted))
            && let Some(first) = change.first_mut()
        {
            first.desc = format!("{} The text reads {quoted}, exactly.", first.desc.trim_end());
        }
    }
    let mut same = items("style_that_stay_the_same");
    if same.is_empty() {
        same.push(Item { kind: "style_reference".into(), desc: "The style of image 1: its flat colour fills, edges and palette.".into() });
    }
    let mut caption = EditCaption {
        instruction_caption: Instruction {
            high_level_instruction: d
                .and_then(|d| d.get("high_level_instruction"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map_or_else(|| format!("{} Everything else in image 1 stays as it is.", instruction.trim()), str::to_string),
            content_change_instructions: change,
            content_that_stay_the_same: items("content_that_stay_the_same"),
            style_change_instructions: items("style_change_instructions"),
            style_that_stay_the_same: same,
        },
    };
    // Too long for Ideogram's text budget: what stays goes first, from the end of its list.
    let mut text = serde_json::to_string(&caption).unwrap_or_default();
    while text.chars().count() > MAX_CAPTION_CHARS && caption.instruction_caption.content_that_stay_the_same.pop().is_some() {
        text = serde_json::to_string(&caption).unwrap_or_default();
    }
    text
}

/// The caption of `req` from what the model wrote (`None`: it failed).
pub fn assemble(req: &Request<'_>, described: Option<&Value>) -> String {
    match req.format {
        Format::Layout => crate::layout::assemble(described, req.elements, req.instruction),
        Format::Edit => assemble_edit(described, req.elements, req.instruction),
    }
}

/// Asks the captioner at `url` to unload its model, waiting at most a few seconds: for an app
/// that quits while a caption is being written. Best effort.
pub fn release(url: &str) {
    if let Ok(base) = crate::server_url(Some(url)) {
        let _ = post(&agent(Duration::from_secs(3)), &format!("{base}/v1/memory/release"), &json!({}));
    }
}

impl Captioner {
    /// The caption of `req`, assembled from the model's descriptions and VectorCraft's boxes.
    /// `progress` hears each stage; answering `false` cancels. The server's model is released
    /// whatever happens. A failure is the model's: [`assemble`] with `None` makes a caption
    /// without it.
    pub fn caption(&self, comfy_url: &str, req: &Request<'_>, progress: &dyn Fn(Stage) -> bool) -> Result<String> {
        let base = crate::server_url(Some(&self.url))?;
        let quick = agent(Duration::from_secs(60));
        if self.free_comfy {
            if !progress(Stage::FreeingComfy) {
                return Err(Error::Cancelled);
            }
            // Best effort: a ComfyUI that can't free its memory may still leave enough.
            let _ = post(&quick, &format!("{comfy_url}/free"), &json!({ "unload_models": true, "free_memory": true }));
        }
        let body = chat_body(&self.model, req);
        let url = format!("{base}/v1/chat/completions");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(post(&agent(CHAT_TIMEOUT), &url, &body));
        });
        let started = std::time::Instant::now();
        let answer = loop {
            if !progress(Stage::Writing(started.elapsed().as_secs())) {
                break Err(Error::Cancelled);
            }
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(r) => break r,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break Err(Error::Server("captioner request ended without an answer".into())),
            }
        };
        progress(Stage::Releasing);
        let released = post(&quick, &format!("{base}/v1/memory/release"), &json!({}));
        let (status, bytes) = answer?;
        if status != 200 {
            let excerpt: String = String::from_utf8_lossy(&bytes).chars().take(300).collect();
            return Err(Error::Server(format!("captioner refused the request: HTTP {status} {excerpt}")));
        }
        let d = described(&bytes)?;
        // The caption is good even if the release failed; the next release frees the memory.
        drop(released);
        Ok(assemble(req, Some(&d)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn captioner(url: &str) -> Captioner {
        Captioner { url: url.into(), model: "qwen".into(), free_comfy: true }
    }

    fn els() -> Vec<Element> {
        vec![Element { id: "e1".into(), kind: Kind::Edit { instruction: "make the mug teal".into() }, bbox: [100, 100, 400, 300], px: [0; 4] }]
    }

    fn req<'a>(els: &'a [Element], refs: &'a [String], format: Format) -> Request<'a> {
        Request {
            instruction: "In the top left area: make the mug teal",
            render_b64: "AAAA",
            references_b64: refs,
            reference_names: &[],
            elements: els,
            format,
        }
    }

    #[test]
    fn a_caption_frees_comfyui_asks_and_releases_with_our_boxes() {
        let fake = crate::fake::start("20").unwrap();
        fake.state.lock().unwrap().caption = Some(
            json!({"high_level_description": "A teal mug.", "elements": {"e1": {"desc": "A teal mug.", "bbox": [0, 0, 1000, 1000]}}}).to_string(),
        );
        let (els, refs) = (els(), vec!["BBBB".to_string()]);
        let c = captioner(&fake.url).caption(&fake.url, &req(&els, &refs, Format::Layout), &|_| true).unwrap();
        let v: Value = serde_json::from_str(&c).unwrap();
        assert_eq!(v["compositional_deconstruction"]["elements"][0]["bbox"], json!([100, 100, 400, 300]), "{c}");
        let st = fake.state.lock().unwrap();
        assert_eq!(st.calls, vec!["/free", "/v1/chat/completions", "/v1/memory/release"]);
        let chat = &st.chats[0];
        assert_eq!(chat["model"], "qwen");
        assert_eq!(chat["response_format"]["type"], "json_object");
        let content = chat["messages"][1]["content"].as_array().unwrap();
        assert_eq!(content.len(), 3, "the render, the reference and the text");
        assert_eq!(content[0]["image_url"]["url"], "data:image/png;base64,AAAA");
        let text = content[2]["text"].as_str().unwrap();
        assert!(text.contains("make the mug teal") && text.contains("e1: the area to change, top left"), "{text}");
        assert!(!text.contains("100, 100"), "the model gets no numbers to copy or change: {text}");
        assert!(chat["messages"][0]["content"].as_str().unwrap().contains("Never write coordinates"));
    }

    #[test]
    fn an_edit_caption_keeps_ideograms_key_order() {
        let model = json!({"instruction_caption": {"style_that_stay_the_same": [{"type": "style_reference", "desc": "Flat."}], "high_level_instruction": "Teal mug.", "content_change_instructions": [{"desc": "The mug turns teal.", "type": "object_reference:object_modify"}]}});
        let c = assemble_edit(Some(&model), &els(), "x");
        let at = |k: &str| c.find(k).unwrap();
        assert!(
            at("high_level_instruction") < at("content_change_instructions")
                && at("content_change_instructions") < at("content_that_stay_the_same")
                && at("content_that_stay_the_same") < at("style_that_stay_the_same"),
            "{c}"
        );
        assert!(at("\"type\"") < at("\"desc\""), "{c}");
        let fallback = assemble_edit(None, &els(), "make it teal");
        assert!(fallback.contains("In the top left area of image 1: make the mug teal"), "{fallback}");
        assert!(fallback.contains("\"style_change_instructions\":[]"), "all five keys, an empty list too: {fallback}");
    }

    #[test]
    fn the_exact_words_asked_for_are_quoted_as_asked() {
        assert_eq!(quoted_text("add the word SALE in bold red letters"), vec!["SALE"]);
        assert_eq!(quoted_text("write “Grand Opening” and the text \"10% off\""), vec!["10% off", "Grand Opening"]);
        assert!(quoted_text("add the word sale").is_empty(), "no capitals and no quotes: nothing to hold to");
        // The model wrote the word in lower case: the caption still carries it as asked.
        let model = json!({"instruction_caption": {"content_change_instructions": [{"type": "object_add", "desc": "Add the word sale in red on the banner from image 1."}]}});
        let c = assemble_edit(Some(&model), &els(), "In the top area: add the word SALE in bold red letters");
        assert!(c.contains("The text reads \\\"SALE\\\", exactly."), "{c}");
        let kept = json!({"instruction_caption": {"content_change_instructions": [{"type": "object_add", "desc": "Add \"SALE\" in bold red."}]}});
        assert!(!assemble_edit(Some(&kept), &els(), "add the word SALE").contains("text reads"), "already quoted: left as it is");
    }

    #[test]
    fn references_are_named_by_their_place_and_a_long_caption_is_cut_from_what_stays() {
        let (els, refs) = (els(), vec!["BBBB".to_string(), "CCCC".to_string()]);
        let names = vec!["the selected artwork #4".to_string(), "leaves.png".to_string()];
        let mut r = req(&els, &refs, Format::Edit);
        r.reference_names = &names;
        let body = chat_body("m", &r);
        let content = body["messages"][1]["content"].as_array().unwrap();
        assert_eq!(content[1]["image_url"]["url"], "data:image/png;base64,BBBB", "image 2 is the first reference");
        let text = content[3]["text"].as_str().unwrap();
        assert!(text.contains("Image 2 is a reference: the selected artwork #4.") && text.contains("Image 3 is a reference: leaves.png."), "{text}");
        let long: Vec<Value> = (0..200).map(|i| json!({"type": "object_reference:object_same", "desc": format!("Object {i} from image 1, unchanged, with a long description of its look.")})).collect();
        let c = assemble_edit(Some(&json!({"content_that_stay_the_same": long})), &els, "x");
        assert!(c.chars().count() <= 6000, "{}", c.len());
        assert!(c.contains("\"content_that_stay_the_same\":[") && c.contains("Object 0 "), "the first ones are kept");
    }

    #[test]
    fn a_failure_or_a_bad_caption_still_releases_the_model() {
        let (els, refs) = (els(), vec![]);
        let fake = crate::fake::start("20").unwrap();
        fake.state.lock().unwrap().caption_fails = true;
        let e = captioner(&fake.url).caption(&fake.url, &req(&els, &refs, Format::Layout), &|_| true).unwrap_err().to_string();
        assert!(e.contains("500"), "{e}");
        assert_eq!(fake.state.lock().unwrap().calls.last().map(String::as_str), Some("/v1/memory/release"));

        let fake = crate::fake::start("20").unwrap();
        fake.state.lock().unwrap().caption = Some("Sure! Here is a caption: a teal mug".into());
        let e = captioner(&fake.url).caption(&fake.url, &req(&els, &refs, Format::Layout), &|_| true).unwrap_err().to_string();
        assert!(e.contains("not JSON"), "{e}");
        assert_eq!(fake.state.lock().unwrap().calls.last().map(String::as_str), Some("/v1/memory/release"));
    }

    #[test]
    fn a_cancel_releases_the_model_too() {
        let (els, refs) = (els(), vec![]);
        let fake = crate::fake::start("20").unwrap();
        let e = captioner(&fake.url).caption(&fake.url, &req(&els, &refs, Format::Edit), &|s| !matches!(s, Stage::Writing(_))).unwrap_err();
        assert!(matches!(e, Error::Cancelled));
        assert!(fake.state.lock().unwrap().calls.iter().any(|c| c == "/v1/memory/release"));
    }

    #[test]
    fn a_fenced_reply_is_unwrapped() {
        let reply = json!({ "choices": [{ "message": { "content": "```json\n{\"high_level_description\": \"a kite\"}\n```" } }] });
        assert_eq!(described(reply.to_string().as_bytes()).unwrap(), json!({"high_level_description": "a kite"}));
    }
}
