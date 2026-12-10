//! ComfyUI's HTTP API, blocking: `GET /system_stats`, `POST /upload/image`, `POST /prompt`,
//! `GET /history/<prompt id>`, `GET /view` and `POST /interrupt`.
//!
//! A run is waited for by polling `/history`, which ComfyUI fills when the run ends (with its
//! outputs, or its error), so no websocket is needed. Polling also bridges the moment between
//! ComfyUI saying a run succeeded and recording its outputs.

use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::{Error, Result};

/// The most bytes read from one reply: a result image of a large artboard fits well within it.
const MAX_REPLY: u64 = 512 * 1024 * 1024;

/// How long one request may take to connect and answer (not the run itself).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// An image a run made, as `/history` names it.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageRef {
    pub filename: String,
    pub subfolder: String,
    pub kind: String,
}

/// What a run is doing, for its progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Uploading the render and mask.
    Uploading,
    /// Queued or running in ComfyUI; the seconds since it was queued.
    Running(u64),
    /// Downloading the result.
    Downloading,
}

/// One ComfyUI server.
pub struct Client {
    base: String,
    agent: ureq::Agent,
    client_id: String,
}

impl Client {
    /// A client of the server at `base` (see [`crate::server_url`]).
    pub fn new(base: &str) -> Client {
        let config = ureq::Agent::config_builder().timeout_global(Some(REQUEST_TIMEOUT)).http_status_as_error(false).build();
        Client { base: base.trim_end_matches('/').to_string(), agent: ureq::Agent::new_with_config(config), client_id: client_id() }
    }

    fn unreachable(&self, e: impl std::fmt::Display) -> Error {
        Error::Unreachable { url: self.base.clone(), message: e.to_string() }
    }

    /// The reply's status and body.
    fn read(&self, r: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<(u16, Vec<u8>)> {
        let mut r = r.map_err(|e| self.unreachable(e))?;
        let status = r.status().as_u16();
        let body = r.body_mut().with_config().limit(MAX_REPLY).read_to_vec().map_err(|e| self.unreachable(e))?;
        Ok((status, body))
    }

    fn json_of(&self, what: &str, (status, body): (u16, Vec<u8>)) -> Result<Value> {
        if status != 200 {
            return Err(Error::Server(format!("refused {what}: HTTP {status} {}", excerpt(&body))));
        }
        serde_json::from_slice(&body).map_err(|e| Error::Server(format!("sent a reply to {what} that is not JSON: {e}")))
    }

    fn get(&self, path: &str) -> Result<Value> {
        let r = self.agent.get(format!("{}{path}", self.base)).call();
        self.json_of(path, self.read(r)?)
    }

    /// `/system_stats`: the server's version and devices. Checks the server can be reached.
    pub fn system_stats(&self) -> Result<Value> {
        self.get("/system_stats")
    }

    /// Uploads PNG `data` to ComfyUI's input folder as `filename` → the name a `LoadImage` node
    /// takes.
    pub fn upload_image(&self, data: &[u8], filename: &str) -> Result<String> {
        let boundary = format!("vectorcraft-{}", self.client_id);
        let name: String = filename.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')).collect();
        let mut body = Vec::with_capacity(data.len() + 512);
        body.extend(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"{name}\"\r\nContent-Type: image/png\r\n\r\n")
                .as_bytes(),
        );
        body.extend(data);
        for (k, v) in [("overwrite", "true"), ("type", "input")] {
            body.extend(format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}").as_bytes());
        }
        body.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
        let r = self
            .agent
            .post(format!("{}/upload/image", self.base))
            .header("Content-Type", format!("multipart/form-data; boundary={boundary}"))
            .send(&body[..]);
        let info = self.json_of(&format!("the upload of {name}"), self.read(r)?)?;
        let uploaded = info.get("name").and_then(Value::as_str).ok_or_else(|| Error::Server("named no file for the upload".into()))?;
        Ok(match info.get("subfolder").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            Some(sub) => format!("{sub}/{uploaded}"),
            None => uploaded.to_string(),
        })
    }

    /// Queues `workflow` → its prompt id. A workflow ComfyUI refuses (a missing model file, a
    /// node it doesn't have) fails here with ComfyUI's reasons.
    pub fn queue(&self, workflow: &Map<String, Value>) -> Result<String> {
        let body = json!({ "prompt": workflow, "client_id": self.client_id }).to_string();
        let r = self.agent.post(format!("{}/prompt", self.base)).header("Content-Type", "application/json").send(body);
        let (status, bytes) = self.read(r)?;
        if status != 200 {
            return Err(Error::Server(format!("refused the workflow: {}", refusal(&bytes))));
        }
        let v: Value = serde_json::from_slice(&bytes).map_err(|e| Error::Server(format!("sent a queue reply that is not JSON: {e}")))?;
        v.get("prompt_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| Error::Server("named no prompt id for the queued workflow".into()))
    }

    /// Waits for prompt `id` to end → the images of `output_node`. Polls `/history` every `poll`;
    /// `progress` hears how long it has run, and stopping it (answering `false`) interrupts the run.
    /// Fails after `timeout`.
    pub fn wait(&self, id: &str, output_node: &str, timeout: Duration, poll: Duration, progress: &dyn Fn(Stage) -> bool) -> Result<Vec<ImageRef>> {
        let started = Instant::now();
        loop {
            if !progress(Stage::Running(started.elapsed().as_secs())) {
                self.interrupt();
                return Err(Error::Cancelled);
            }
            let history = self.get(&format!("/history/{id}"))?;
            if let Some(entry) = history.get(id) {
                let status = entry.get("status");
                let images = images_of(entry, output_node);
                if status.and_then(|s| s.get("status_str")).and_then(Value::as_str) == Some("error") {
                    return Err(Error::Server(run_error(status)));
                }
                let completed = status.and_then(|s| s.get("completed")).and_then(Value::as_bool) == Some(true);
                if !images.is_empty() {
                    return Ok(images);
                }
                if completed {
                    return Err(Error::Server(format!("finished, but output node {output_node} made no image")));
                }
            }
            if started.elapsed() >= timeout {
                self.interrupt();
                return Err(Error::TimedOut(timeout.as_secs()));
            }
            std::thread::sleep(poll);
        }
    }

    /// The bytes of image `img`.
    pub fn view(&self, img: &ImageRef) -> Result<Vec<u8>> {
        let r = self
            .agent
            .get(format!("{}/view", self.base))
            .query("filename", &img.filename)
            .query("subfolder", &img.subfolder)
            .query("type", &img.kind)
            .call();
        let (status, body) = self.read(r)?;
        if status != 200 {
            return Err(Error::Server(format!("refused the result image {}: HTTP {status}", img.filename)));
        }
        Ok(body)
    }

    /// Asks ComfyUI to stop the run it is running. Best effort: a failure is ignored.
    pub fn interrupt(&self) {
        let _ = self.agent.post(format!("{}/interrupt", self.base)).header("Content-Type", "application/json").send("{}");
    }
}

/// A client id for ComfyUI's queue: different for each client.
fn client_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(Instant::now().elapsed().as_nanos());
    format!("{:016x}", h.finish())
}

fn images_of(entry: &Value, output_node: &str) -> Vec<ImageRef> {
    let list = entry.get("outputs").and_then(|o| o.get(output_node)).and_then(|o| o.get("images")).and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .filter_map(|i| {
            let s = |k: &str| i.get(k).and_then(Value::as_str).map(str::to_string);
            Some(ImageRef {
                filename: s("filename")?,
                subfolder: s("subfolder").unwrap_or_default(),
                kind: s("type").unwrap_or_else(|| "output".into()),
            })
        })
        .collect()
}

/// What failed in a run, from its `/history` status messages.
fn run_error(status: Option<&Value>) -> String {
    let messages = status.and_then(|s| s.get("messages")).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let failure = messages.iter().find_map(|m| match m.as_array().map(Vec::as_slice) {
        Some([kind, data]) if kind.as_str() == Some("execution_error") => Some(data),
        _ => None,
    });
    match failure {
        Some(d) => {
            let s = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("?").to_string();
            format!("failed in node {} ({}): {}", s("node_id"), s("node_type"), s("exception_message").trim())
        }
        None => "failed (no reason given)".into(),
    }
}

/// ComfyUI's reasons for refusing a workflow: its error message and each node's errors.
fn refusal(body: &[u8]) -> String {
    let Ok(v) = serde_json::from_slice::<Value>(body) else { return excerpt(body) };
    let mut parts = vec![];
    if let Some(m) = v.get("error").and_then(|e| e.get("message")).and_then(Value::as_str) {
        parts.push(m.to_string());
    }
    for (node, errs) in v.get("node_errors").and_then(Value::as_object).into_iter().flatten() {
        let class = errs.get("class_type").and_then(Value::as_str).unwrap_or("?");
        for e in errs.get("errors").and_then(Value::as_array).into_iter().flatten() {
            let msg = e.get("message").and_then(Value::as_str).unwrap_or("");
            let details = e.get("details").and_then(Value::as_str).unwrap_or("");
            parts.push(format!("node {node} ({class}): {msg} {details}").trim().to_string());
        }
    }
    if parts.is_empty() { excerpt(body) } else { parts.join("; ") }
}

/// At most 300 characters of a reply, for an error.
fn excerpt(body: &[u8]) -> String {
    String::from_utf8_lossy(body).chars().take(300).collect()
}
