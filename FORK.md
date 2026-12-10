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

### AI Edit panel and Ideogram 4.6

*Window › AI Edit* does the same run from a panel. Select artwork, type how it should change and
click **Add Comment**: `comfyui.comment` draws an unfilled magenta box over the selection on the
`@ai-edit` layer (made on top, not printing, when there is none) with the text as its note, and your
current layer and selection stay as they were. The panel lists the comments (`comfyui.comments`) with
Select and Delete, and has the model (Krea 2 Turbo or Ideogram 4.6), a style prompt, a seed (empty:
random), *Vectorize the result*, and the ComfyUI address with **Check** (`comfyui.status`).
**Generate** runs in the background with progress and Cancel, like the menu item.

The `ideogram_4_6` preset is Comfy Org's Ideogram 4.6 image-edit template (MIT, see ASSETS.md) in API
format with the region mask added: Snapback restores unchanged pixels and a masked composite keeps
everything outside the boxes identical. It needs, in ComfyUI's `models/` folder,
`diffusion_models/ideogram_4.6_int8_convrot.safetensors`, `text_encoders/qwen3vl_8b_fp8_scaled.safetensors`
and `vae/flux2-vae.safetensors`, and a ComfyUI with the Ideogram 4.6 nodes (0.48.0 has them). A 512 ×
512 pt artboard takes about 2.5 minutes on Apple Silicon.

### AI Edit in the task bar, the AI Edit tool and the local captioner

With artwork selected, the Contextual Task Bar has **AI Edit** (also *Object › AI Edit…*,
which Keyboard Shortcuts can bind). Its popover takes the instruction (Enter or **Generate** runs it; **Add Comment** only marks
the area), the model, **Whole Image** (one generation per artboard with every comment, one mask) or
**Per Area** (one generation per comment, of its area with some context round it), style presets
(`comfyui.stylePresets`; written for Krea 2 and Ideogram's prompting advice), and reference images:
**Use Selection** takes the selected art (rendered alone), **Add Image File…** a file. Ideogram 4.6
takes up to 4 references; Krea 2 Turbo none, and says so. The selection runs as
`comfyui.editSelection` (its padded bounds, no comment box).

The **AI Edit tool** (Shift+I, with Artboard and Slice) drags a rectangle and opens the same popover
there; clicking a box already on the `@ai-edit` layer opens it with that comment's text to change.

Results are rendered on white where the artboard is clear (ComfyUI drops alpha, which turned clear
areas black) and placed cropped to the marked areas, the feathered mask as their alpha.

**Prompt expansion** (Ideogram 4.6): *Off*, *Local Captioner* or *Magic Prompt* (the template's own
node, about 10 minutes per caption on a laptop). The local captioner is any OpenAI-style chat server
on this computer, such as Splash with a Qwen model: set its address and model id in the AI Edit
panel (kept in `AI Edit.json` next to the preferences). A run asks ComfyUI to free its memory
(optional), asks the server for Ideogram's JSON caption from the instruction and the render, checks
the JSON, then always asks the server to release its model (`POST /v1/memory/release`), on errors and
Cancel too. A caption that fails falls back to the plain prompt, with a status message. **Captions follow Ideogram 4.6's open-source prompting guide.** An edit sends Ideogram's
*instruction caption* (the guide's caption for any run with reference images): five keys in the
guide's order, every entry `type` then `desc`, image 1 the artwork and images 2… the references,
each named for the captioner by what it is (`references: [{id|path|dataBase64, name?}]`), places in
words, the exact words asked for kept in double quotes, style changes naming both ends, and
at most about 6000 characters (Ideogram reads 2048 text tokens). Without the captioner, an
Ideogram prompt ends "Everything else in image 1 stays the same." Renders and references wider
than 6:1 are refused, as Ideogram can't take them. The sampler is the guide's preset (12 steps, mu
1.25, std 2.25, alpha 0.25) and Snapback stays on.

**Boxes are VectorCraft's, never the model's.** The *Layout* caption (`captionFormat: "layout"`,
not the guide's format for an edit, kept to compare with) is Ideogram's text-to-image caption of
the edited image: every element has a `bbox` of `[y_min, x_min, y_max,
x_max]` on the 0–1000 grid of the very image sent to ComfyUI, computed in `crates/comfy/src/layout.rs`
from the edit areas and the artwork's main objects (top-level objects, clipped to the frame; tiny
ones, the background, hidden and `@ai-edit` layers, and objects inside an edit area left out; at
most 16, edit areas first). The model gets the elements by id with their places in words and writes
only their descriptions; the caption is assembled with our boxes and the keys in Ideogram's order,
and any box the model writes is dropped. A reply that can't be read still sends our boxes with your
instructions. *Edit instruction* sends an `instruction_caption` instead (places in words, no
boxes). `boxesOverlay: <folder>` saves each image sent and the same with its boxes drawn
(`<artboard>_sent.png`, `<artboard>_boxes.png`). The caption
used is shown in the popover and the panel, to change and run again (`caption`). The default is the
local captioner once it is set up, else Off.

The code: `crates/ui-egui/src/panels/ai_edit.rs`, with hook lines in `panels.rs`, `state.rs`,
`lib.rs`, `app.rs` and `menus/tree.rs`; the commands are in `crates/engine/src/cmd/comfyui.rs`.

## Keeping up with upstream

```sh
git remote add upstream https://github.com/storytold/vectorcraft.git   # once
scripts/sync_upstream.sh                                               # fetch, move upstream-main, rebase, cargo check, bridge tests
git push --force-with-lease origin feat/artboard-tool-and-comfy-bridge
```

`upstream-main` mirrors `upstream/main`. Never commit to it. If the rebase stops on a conflict, it
will almost always be in one of the marked hooks: keep upstream's side and add the hook line back.
