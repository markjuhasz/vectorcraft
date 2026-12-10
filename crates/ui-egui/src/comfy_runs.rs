//! ComfyUI Region Edit off the UI thread. Object › ComfyUI Region Edit… opens the command's
//! parameter dialog; its OK prepares the run at once ([`ComfyRun::prepare`]: the `@ai-edit` boxes
//! found, the artboards rendered, so a bad setting or nothing to edit fails before anything is
//! sent) and talks to ComfyUI on a thread of its own ([`start`]) while editing goes on. The status
//! bar shows which artboard it is on and for how long, and after the progress window's delay the
//! window shows it too, with Cancel (`comfyui.cancelRuns`, which also asks ComfyUI to stop) and
//! Continue in Background (`comfyui.hideRuns`).
//!
//! When ComfyUI is done, what came back is handed to `comfyui.edit` with the same parameters
//! ([`Generated::hand_in`]), which places it as one undo step in the document the run was started
//! in, unless that document was closed or reverted meanwhile: then nothing changes and the status
//! bar says so. The control channel, MCP and scripts run the command at once, and so does the web
//! build (which can't reach ComfyUI) and unit tests that don't set `off_the_ui_thread`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use serde_json::{Value, json};
use vectorcraft_engine::cmd::comfyui::{ComfyRun, Generated, Progress, Stage};

use crate::{VectorcraftApp, export_progress};

/// The command the dialog runs.
pub const COMMAND: &str = "comfyui.edit";

/// What the status bar and the progress window say.
const LABEL: &str = "Editing regions with ComfyUI";

type Done = (ComfyRun, Result<Generated, String>);

/// What a run reports: the artboard it is on (from 1), how many, its stage (0 uploading, 1
/// running, 2 downloading, 3 freeing ComfyUI's memory, 4 writing the caption) and the seconds
/// it has been at it.
type Counts = Arc<[AtomicU64; 4]>;

/// A run talking to ComfyUI.
pub struct Running {
    pub(crate) started: f64,
    cancel: Arc<AtomicBool>,
    counts: Counts,
    pub hidden: bool,
    done: Receiver<Done>,
    /// The local captioner it uses, released if the app quits while it writes.
    captioner: Option<String>,
}

impl Drop for Running {
    fn drop(&mut self) {
        // Quitting mid-caption: stop the run and have the captioner unload its model, so it
        // doesn't keep the memory ComfyUI needs. A run that ended has released it already.
        let stage = self.counts[2].load(Ordering::Relaxed);
        if let Some(url) = &self.captioner
            && matches!(stage, 3 | 4)
            && self.done.try_recv().is_err()
        {
            self.cancel.store(true, Ordering::Relaxed);
            vectorcraft_engine::cmd::comfyui::release_captioner(url);
        }
    }
}

impl Running {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn shown(&self) -> bool {
        !self.hidden && !self.cancelled()
    }

    /// What it is doing, in words.
    fn step(&self) -> String {
        let [n, of, stage, secs] = &*self.counts;
        let (n, of, secs) = (n.load(Ordering::Relaxed).max(1), of.load(Ordering::Relaxed).max(1), secs.load(Ordering::Relaxed));
        let (n, of, secs) = (n.to_string(), of.to_string(), secs.to_string());
        let args = [("n", n.as_str()), ("of", of.as_str()), ("secs", secs.as_str())];
        match stage.load(Ordering::Relaxed) {
            0 => crate::i18n::fmt(crate::i18n::t("Artboard {n} of {of}: sending it to ComfyUI…"), &args),
            3 => crate::i18n::fmt(crate::i18n::t("Artboard {n} of {of}: freeing ComfyUI's memory…"), &args),
            4 => crate::i18n::fmt(crate::i18n::t("Artboard {n} of {of}: writing the caption ({secs} s)…"), &args),
            2 => crate::i18n::fmt(crate::i18n::t("Artboard {n} of {of}: getting the result…"), &args),
            _ => crate::i18n::fmt(crate::i18n::t("Artboard {n} of {of}: running in ComfyUI ({secs} s)…"), &args),
        }
    }

    fn fraction(&self) -> Option<f32> {
        let [n, of, stage, _] = &*self.counts;
        let of = of.load(Ordering::Relaxed);
        (of > 0).then(|| {
            let done = n.load(Ordering::Relaxed).saturating_sub(1) as f32 + if stage.load(Ordering::Relaxed) == 2 { 0.9 } else { 0.1 };
            (done / of as f32).min(1.0)
        })
    }
}

/// The runs going on.
#[derive(Default)]
pub struct ComfyRuns {
    pub running: Vec<Running>,
    /// Set by unit tests whose app runs ComfyUI off the UI thread.
    pub(crate) off_the_ui_thread: bool,
}

/// Does `app` run ComfyUI off the UI thread? Where documents open off it.
pub fn available(app: &VectorcraftApp) -> bool {
    app.comfy_runs.off_the_ui_thread || crate::opening::available()
}

/// Runs `comfyui.edit` with `p` on a thread of its own → `{background: true, status}`; where no
/// thread can run it, at once (the command's result).
pub fn start(app: &mut VectorcraftApp, p: Value) -> Result<Value, String> {
    if !available(app) {
        return app.run(COMMAND, p);
    }
    let run = ComfyRun::prepare(&mut app.session, &p).map_err(|e| e.to_string())?;
    let captioner = run.captioner_url();
    let (tx, done) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&cancel);
    let counts: Counts = Arc::new([AtomicU64::new(1), AtomicU64::new(run.artboards() as u64), AtomicU64::new(0), AtomicU64::new(0)]);
    let report = Arc::clone(&counts);
    std::thread::Builder::new()
        .name("vectorcraft-comfyui".into())
        .spawn(move || {
            let progress = |p: Progress| {
                let [n, of, stage, secs] = &*report;
                n.store(p.artboard as u64, Ordering::Relaxed);
                of.store(p.of as u64, Ordering::Relaxed);
                let (code, s) = match p.stage {
                    Stage::Uploading => (0, 0),
                    Stage::Running(s) => (1, s),
                    Stage::Downloading => (2, 0),
                    Stage::FreeingComfy => (3, 0),
                    Stage::Captioning(s) => (4, s),
                };
                stage.store(code, Ordering::Relaxed);
                secs.store(s, Ordering::Relaxed);
                !stop.load(Ordering::Relaxed)
            };
            let made = vectorcraft_engine::guard::catch_panic(|| run.run(&progress))
                .map_err(|msg| format!("internal error: {msg} (please report this bug)"))
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = tx.send((run, made));
        })
        .map_err(|e| e.to_string())?;
    let started = export_progress::now(app);
    app.comfy_runs.running.push(Running { started, cancel, counts, hidden: false, done, captioner });
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
    let status = format!("{}…", crate::i18n::msg(LABEL));
    app.status(status.clone());
    Ok(json!({ "background": true, "status": status }))
}

/// Places the runs that are done (each frame), in the order they were started; not while a dialog
/// is open, an interaction is open or a tool drags, as [`crate::trace_runs::poll`].
pub fn poll(app: &mut VectorcraftApp) {
    if app.asking_dialog_open() || app.session.in_interaction() || (app.session.tool_busy() && app.session.pointer_held()) {
        return;
    }
    let mut i = 0;
    while let Some(r) = app.comfy_runs.running.get(i) {
        let done = match r.done.try_recv() {
            Ok(done) => Some(done),
            Err(TryRecvError::Empty) => {
                // The status bar follows the first run shown.
                if i == 0 && !r.cancelled() {
                    let step = r.step();
                    if app.ui.status != step {
                        app.ui.status = step;
                    }
                }
                i += 1;
                continue;
            }
            Err(TryRecvError::Disconnected) => None,
        };
        let r = app.comfy_runs.running.remove(i);
        app.ui.status.clear();
        finish(app, &r, done);
    }
}

/// Waits for every run to end and places it as [`poll`] does.
#[cfg(test)]
pub(crate) fn finish_all(app: &mut VectorcraftApp) {
    while let Some(r) = app.comfy_runs.running.first() {
        let done = r.done.recv().ok();
        let r = app.comfy_runs.running.remove(0);
        finish(app, &r, done);
    }
}

fn finish(app: &mut VectorcraftApp, r: &Running, done: Option<Done>) {
    if r.cancelled() {
        app.status(vectorcraft_engine::EngineError::Cancelled.to_string());
        return;
    }
    let (run, generated) = match done {
        Some((run, Ok(g))) => (run, g),
        Some((_, Err(e))) => {
            app.status(format!("ComfyUI Region Edit failed: {e}"));
            return;
        }
        None => {
            app.status("ComfyUI Region Edit failed: internal error: its thread stopped (please report this bug)");
            return;
        }
    };
    let Some(i) = app.session.documents().iter().position(|st| st.uid == run.doc()) else {
        app.status("ComfyUI finished, but its document was closed");
        return;
    };
    app.session.set_active(i);
    if run.reverted(&app.session) {
        app.status("ComfyUI finished, but its document was reverted: run it again");
        return;
    }
    generated.hand_in(&mut app.session);
    match app.run(COMMAND, run.params().clone()) {
        Ok(v) => {
            let n = v["artboards"].as_array().map_or(0, Vec::len);
            // The caption it ran with, for the popover's "Caption used" to show and edit.
            let caption = v["artboards"].as_array().and_then(|a| a.iter().find_map(|e| e["caption"].as_str())).map(str::to_string);
            if caption.is_some() {
                app.ai_edit.last_caption = caption;
            }
            if let Some(w) = v["captionWarning"].as_str() {
                app.status(w.to_string());
                return;
            }
            app.status(crate::i18n::msg_n(
                n as u64,
                "ComfyUI edited {n} artboard: it is on a new layer",
                "ComfyUI edited {n} artboards: each is on a new layer",
                &[],
            ));
        }
        Err(e) => app.status(format!("ComfyUI Region Edit failed: {e}")),
    }
}

/// Cancel: every run stops, asks ComfyUI to stop, and changes nothing → `{cancelled: n}`.
pub fn cancel_all(app: &mut VectorcraftApp) -> Value {
    let mut n = 0;
    for r in app.comfy_runs.running.iter().filter(|r| !r.cancelled()) {
        r.cancel.store(true, Ordering::Relaxed);
        n += 1;
    }
    json!({ "cancelled": n })
}

/// Continue in Background → `{hidden: n}`.
pub fn hide_all(app: &mut VectorcraftApp) -> Value {
    let mut n = 0;
    for r in app.comfy_runs.running.iter_mut().filter(|r| r.shown()) {
        r.hidden = true;
        n += 1;
    }
    json!({ "hidden": n })
}

pub fn any_running(app: &VectorcraftApp) -> bool {
    app.comfy_runs.running.iter().any(|r| !r.cancelled())
}

pub fn any_shown(app: &VectorcraftApp) -> bool {
    app.comfy_runs.running.iter().any(Running::shown)
}

/// How far the first run going on has got and what it is doing, for the AI Edit panel.
pub fn progress(app: &VectorcraftApp) -> Option<(Option<f32>, String)> {
    let r = app.comfy_runs.running.iter().find(|r| !r.cancelled())?;
    Some((r.fraction(), r.step()))
}

/// The progress window of the first run it shows.
pub(crate) fn shown(app: &VectorcraftApp) -> Option<export_progress::Shown> {
    let first = app.comfy_runs.running.iter().find(|r| r.shown())?;
    Some(export_progress::Shown {
        title: format!("{}…", crate::i18n::msg(LABEL)),
        step: first.step(),
        fraction: first.fraction(),
        counts: None,
        queued: None,
        started: first.started,
        cancel: "comfyui.cancelRuns",
        hide: Some("comfyui.hideRuns"),
    })
}
