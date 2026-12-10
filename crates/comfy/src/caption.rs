//! The local captioner: an OpenAI-style chat server (such as Splash running a Qwen model) turns
//! an edit request and the render into the JSON caption Ideogram 4.6 reads, in seconds instead of
//! the minutes the in-graph Magic Prompt node takes.
//!
//! A caption is one round trip: optionally ask ComfyUI to free its memory (`POST /free`), send
//! `POST /v1/chat/completions` (the server loads its model on demand), then always ask the server
//! to unload it again (`POST /v1/memory/release`), on success, failure and cancel alike, so
//! ComfyUI gets the memory back. The server itself keeps running: it is never started or stopped
//! here.

use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::{Error, Result};

/// The instructions the captioner follows (written for VectorCraft; see ASSETS.md).
pub const SYSTEM_PROMPT: &str = include_str!("../caption_prompt.md");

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

/// The chat request for `request`, with the render (a base64 PNG) as image 1 and the references
/// after it.
pub fn chat_body(model: &str, request: &str, render_b64: Option<&str>, references_b64: &[String]) -> Value {
    let image = |b64: &str| json!({ "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{b64}") } });
    let mut content = vec![];
    let text = match render_b64 {
        Some(r) => {
            content.push(image(r));
            content.extend(references_b64.iter().map(|b| image(b)));
            let refs = match references_b64.len() {
                0 => String::new(),
                n => format!(" Images 2 to {} are references.", n + 1),
            };
            format!("Edit request for image 1:{refs} {request}")
        }
        None => format!("New image. Request: {request}"),
    };
    content.push(json!({ "type": "text", "text": text }));
    json!({
        "model": model,
        "messages": [
            { "role": "system", "content": SYSTEM_PROMPT },
            { "role": "user", "content": content },
        ],
        "temperature": 0.7,
        "response_format": { "type": "json_object" },
        "reasoning_effort": "none",
    })
}

/// The caption in a chat reply, checked: a JSON object that is an Ideogram edit caption
/// (`instruction_caption`) or a new-image one (`high_level_description`), compacted.
pub fn caption_of(reply: &[u8]) -> Result<String> {
    let v: Value = serde_json::from_slice(reply).map_err(|e| Error::Server(format!("captioner sent a reply that is not JSON: {e}")))?;
    let text =
        v.pointer("/choices/0/message/content").and_then(Value::as_str).ok_or_else(|| Error::Server("captioner's reply holds no message".into()))?;
    let text = text.trim();
    // Some models still wrap it in a code fence.
    let text = text.strip_prefix("```json").or_else(|| text.strip_prefix("```")).map_or(text, |t| t.trim_end().trim_end_matches("```")).trim();
    let caption: Value = serde_json::from_str(text).map_err(|e| Error::Server(format!("captioner wrote a caption that is not JSON: {e}")))?;
    let ok = caption.get("instruction_caption").is_some_and(Value::is_object) || caption.get("high_level_description").is_some_and(Value::is_string);
    if !ok {
        return Err(Error::Server("captioner wrote JSON that is not an Ideogram caption".into()));
    }
    Ok(caption.to_string())
}

/// Asks the captioner at `url` to unload its model, waiting at most a few seconds: for an app
/// that quits while a caption is being written. Best effort.
pub fn release(url: &str) {
    if let Ok(base) = crate::server_url(Some(url)) {
        let _ = post(&agent(Duration::from_secs(3)), &format!("{base}/v1/memory/release"), &json!({}));
    }
}

impl Captioner {
    /// The caption for `request` over the render (base64 PNG) and references. `progress` hears
    /// each stage; answering `false` cancels. The server's model is released whatever happens.
    pub fn caption(
        &self,
        comfy_url: &str,
        request: &str,
        render_b64: Option<&str>,
        references_b64: &[String],
        progress: &dyn Fn(Stage) -> bool,
    ) -> Result<String> {
        let base = crate::server_url(Some(&self.url))?;
        let quick = agent(Duration::from_secs(60));
        if self.free_comfy {
            if !progress(Stage::FreeingComfy) {
                return Err(Error::Cancelled);
            }
            // Best effort: a ComfyUI that can't free its memory may still leave enough.
            let _ = post(&quick, &format!("{comfy_url}/free"), &json!({ "unload_models": true, "free_memory": true }));
        }
        let body = chat_body(&self.model, request, render_b64, references_b64);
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
        let caption = caption_of(&bytes)?;
        // The caption is good even if the release failed; the next release frees the memory.
        drop(released);
        Ok(caption)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn captioner(url: &str) -> Captioner {
        Captioner { url: url.into(), model: "qwen".into(), free_comfy: true }
    }

    #[test]
    fn a_caption_frees_comfyui_asks_and_releases() {
        let fake = crate::fake::start("20").unwrap();
        let c = captioner(&fake.url).caption(&fake.url, "make the mug teal", Some("AAAA"), &["BBBB".into()], &|_| true).unwrap();
        assert!(c.contains("instruction_caption"), "{c}");
        let st = fake.state.lock().unwrap();
        assert_eq!(st.calls, vec!["/free", "/v1/chat/completions", "/v1/memory/release"]);
        let chat = &st.chats[0];
        assert_eq!(chat["model"], "qwen");
        assert_eq!(chat["response_format"]["type"], "json_object");
        let content = chat["messages"][1]["content"].as_array().unwrap();
        assert_eq!(content.len(), 3, "the render, the reference and the text");
        assert_eq!(content[0]["image_url"]["url"], "data:image/png;base64,AAAA");
        assert!(content[2]["text"].as_str().unwrap().contains("make the mug teal"));
        assert!(chat["messages"][0]["content"].as_str().unwrap().contains("flat vector style"));
    }

    #[test]
    fn a_failure_or_a_bad_caption_still_releases_the_model() {
        let fake = crate::fake::start("20").unwrap();
        fake.state.lock().unwrap().caption_fails = true;
        let e = captioner(&fake.url).caption(&fake.url, "x", None, &[], &|_| true).unwrap_err().to_string();
        assert!(e.contains("500"), "{e}");
        assert_eq!(fake.state.lock().unwrap().calls.last().map(String::as_str), Some("/v1/memory/release"));

        let fake = crate::fake::start("20").unwrap();
        fake.state.lock().unwrap().caption = Some("Sure! Here is a caption: a teal mug".into());
        let e = captioner(&fake.url).caption(&fake.url, "x", None, &[], &|_| true).unwrap_err().to_string();
        assert!(e.contains("not JSON"), "{e}");
        assert_eq!(fake.state.lock().unwrap().calls.last().map(String::as_str), Some("/v1/memory/release"));

        let fake = crate::fake::start("20").unwrap();
        fake.state.lock().unwrap().caption = Some("{\"cat\": 1}".into());
        assert!(captioner(&fake.url).caption(&fake.url, "x", None, &[], &|_| true).is_err());
    }

    #[test]
    fn a_cancel_releases_the_model_too() {
        let fake = crate::fake::start("20").unwrap();
        let e = captioner(&fake.url).caption(&fake.url, "x", None, &[], &|s| !matches!(s, Stage::Writing(_))).unwrap_err();
        assert!(matches!(e, Error::Cancelled));
        assert!(fake.state.lock().unwrap().calls.iter().any(|c| c == "/v1/memory/release"));
    }

    #[test]
    fn a_fenced_caption_is_unwrapped() {
        let reply = json!({ "choices": [{ "message": { "content": "```json\n{\"high_level_description\": \"a kite\"}\n```" } }] });
        assert_eq!(caption_of(reply.to_string().as_bytes()).unwrap(), "{\"high_level_description\":\"a kite\"}");
    }
}
