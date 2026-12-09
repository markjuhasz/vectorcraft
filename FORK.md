# About this fork

This fork adds two things on top of official VectorCraft, kept apart so `git rebase upstream/main` stays easy:

- **ComfyUI region edit, built into the app**: *Object › ComfyUI Region Edit…* and the commands
  `comfyui.edit`, `comfyui.presets` and `comfyui.status`. The geometry, presets and HTTP client are
  the standalone crate `crates/comfy` (`vectorcraft-comfy`); the command is
  `crates/engine/src/cmd/comfyui.rs`, the background run `crates/ui-egui/src/comfy_runs.rs`. Short
  hooks in shared files: the registry lines in `crates/engine/src/cmd.rs`, `comfy_hand_off` in
  `crates/engine/src/lib.rs` and `session/documents.rs`, and the `comfy_runs` lines in
  `crates/ui-egui/src/{lib,app,opening,export_progress}.rs`, `dialogs/command.rs` and `menus/{run,state,tree,ui_commands}.rs`.
  See [Using it](#comfyui-region-edit) below.
- **ComfyUI bounding-box edit bridge** (the earlier, external version): `integrations/comfyui-bridge/`
  (Python, outside the Rust workspace). See [its README](integrations/comfyui-bridge/README.md).
- **Artboard tool gutter snapping**: the `gutter` option of the Artboard tool (Shift+O). With Smart
  Guides on, a moved or resized artboard snaps to sit exactly that far from a neighbouring artboard.
  The Control bar and Properties show a Gutter field while the tool is active. The code is in
  `crates/tools/src/xform/artboard/gutter.rs` and `crates/ui-egui/src/panels/artboards/gutter.rs`, with
  short hooks marked `Fork hook` in `crates/tools/src/xform/artboard.rs` and
  `crates/ui-egui/src/panels/artboards.rs`.

The rest of the Artboard tool (drag to create with a size readout, 8 handles, Shift/Alt resizing,
moving with artwork, Alt-drag duplicate, Smart Guide snapping, renaming on the canvas, and the Control
bar with presets, orientation, X/Y/W/H, Rearrange and Delete) is upstream VectorCraft's own.

## ComfyUI region edit

1. Start ComfyUI (by default VectorCraft looks for it at `http://127.0.0.1:8188`; set
   `VECTORCRAFT_COMFYUI_URL` or type another address in the dialog). For the built-in Krea 2 Turbo
   preset, put these in ComfyUI's `models/` folder: `diffusion_models/krea2_turbo_bf16.safetensors`,
   `text_encoders/qwen3vl_4b_fp8_scaled.safetensors`, `vae/qwen_image_vae.safetensors`
   (`comfyui.presets` lists them).
2. Make a layer whose name starts with `@ai-edit`; text after it is the style prompt
   (`@ai-edit: clean editorial vector illustration`).
3. Draw shapes on it over the areas to change. Each shape's instruction is its note
   (*Window › Attributes*) or else its name in the Layers panel.
4. *Object › ComfyUI Region Edit…*: check the server address, preset and options, then OK. Editing
   goes on while ComfyUI runs; the status bar shows the artboard and the seconds, and the progress
   window has Cancel. Each edited artboard lands on a new top layer `ComfyUI Edit [preset] - <artboard>`,
   all of it one undo step; tick *Trace* to get editable paths instead of an image.

From the control channel or MCP: `engine.execute {command: "comfyui.edit", params: {…}}`. A preset
of your own is `params.preset` as an object with the keys of the bridge's `config.yaml` and
`workflow` set to the ComfyUI API export itself; `comfyui.status {url}` checks the server.

## Keeping up with upstream

```sh
git remote add upstream https://github.com/storytold/vectorcraft.git   # once
scripts/sync_upstream.sh                                               # fetch, move upstream-main, rebase, cargo check, bridge tests
git push --force-with-lease origin feat/artboard-tool-and-comfy-bridge
```

`upstream-main` mirrors `upstream/main`. Never commit to it. If the rebase stops on a conflict, it
will almost always be in one of the marked hooks: keep upstream's side and add the hook line back.
