# VectorCraft ↔ ComfyUI bounding-box edit bridge

> **Built into the app now.** VectorCraft itself connects to ComfyUI: *Object › ComfyUI Region
> Edit…* (or the `comfyui.edit` command) does what this bridge does, with the same `@ai-edit`
> layers, the same Krea 2 Turbo graph and the same preset keys, without Python or the control
> channel. See [FORK.md](../../FORK.md#comfyui-region-edit). This bridge stays for scripted runs
> outside the app.

Draw boxes over parts of your artboards, write what each box should become, and send them through a
local ComfyUI model. The edited art comes back on a new layer, aligned to each artboard, and can be
traced back into vector paths.

```
VectorCraft (--control 7979)  ──JSON lines──▶  cli.py  ──HTTP + websocket──▶  ComfyUI (127.0.0.1:8188)
        ▲                                         │
        └──── new layer "AI Edit [preset] - …" ◀──┘  (one undo step, optional Image Trace)
```

> **Status of the model presets.** `krea_2_turbo` is the default and ships a working graph, tested in
> ComfyUI 0.44.2 (see [Krea 2 Turbo](#krea-2-turbo)). `ideogram_4_6` ships a working graph too, tested
> in ComfyUI 0.48.0 (see [Ideogram 4.6 dev](#ideogram-46-dev)); it needs a ComfyUI with the Ideogram 4.6
> nodes, so its preset has its own `comfy_url`. `custom` is a template: the bridge refuses to run a
> workflow that still holds `REPLACE_ME`. See [Set up a model preset](#3-set-up-a-model-preset).

## 1. Install

Needs Python 3.11 or later.

```sh
cd integrations/comfyui-bridge
python3 -m venv .venv && . .venv/bin/activate
pip install -r requirements-dev.txt     # requirements.txt alone if you won't run the tests
python -m pytest -q tests               # 20 tests, run against a fake VectorCraft and a fake ComfyUI
```

Dependencies: `httpx`, `websockets`, `Pillow`, `numpy`, `pydantic` and `PyYAML` (for `config.yaml`).

## 2. Start VectorCraft with its control channel

Pick one of these.

**A. Fixed port with a token file** (what the spec describes):

```sh
openssl rand -hex 32 > ~/.vectorcraft-control.token && chmod 600 ~/.vectorcraft-control.token
vectorcraft --control 7979 --control-token-file ~/.vectorcraft-control.token
python cli.py --token-file ~/.vectorcraft-control.token --dry-run
```

`VECTORCRAFT_CONTROL_TOKEN` or `VECTORCRAFT_CONTROL_TOKEN_FILE` work too, the same variables the app
reads. Add `--automation-read-root` / `--automation-write-root` if you want to confine what the
channel can touch. The bridge sends images in memory, not as file paths, so it works under them.

**B. The open window, with agents allowed.** Turn on *Let AI agents use this window* and
*Allow Agent Control* in *Edit › Preferences › AI Integrations*. The window then writes
`agent-connection.json` and `agent-control.token` into its settings folder, and the bridge finds
both on its own (`python cli.py --dry-run`). Settings folders it checks:

| Setup | Folder |
|---|---|
| `VECTORCRAFT_CONFIG_DIR` set | that folder |
| Portable copy | `--data-dir <VectorCraftData or the folder holding it>` |
| macOS | `~/Library/Application Support/VectorCraft` |
| Windows | `%APPDATA%\VectorCraft` |
| Linux | `$XDG_CONFIG_HOME/vectorcraft` or `~/.config/vectorcraft` |

With `VECTORCRAFT_NO_PREFS` set, the app keeps no settings folder, so use option A.

## 3. Set up a model preset

1. Build the model's edit or inpaint graph in ComfyUI and check it works there.
2. Export it with *Workflow › Export (API)* and save it as a workflow file, for example over
   `workflows/custom_template.json` (or a new file for a new preset).
3. Open the JSON and note the node IDs (the top-level keys), then update the preset in `config.yaml`:

| Key | Points at | Gets |
|---|---|---|
| `base_image_node` | the `LoadImage` that holds the picture to edit, input `image` | the uploaded artboard PNG |
| `mask_image_node` | a `LoadImage`/`LoadImageMask` for the mask, input `image` | `mask_<artboard>.png` (255 edit, 0 keep) |
| `region_prompt_node` | a bbox or regional-prompt node's text input | the regions as JSON (`region_prompt_format: json`) or one combined prompt (`text`) |
| `global_prompt_node` | the positive prompt, for example `CLIPTextEncode.text` | the global prompt, plus each region's comment when there is no region node |
| `sampler_node` | the sampler | `sampler_overrides` and the seed |
| `output_node` | `SaveImage`/`PreviewImage` | the image the bridge downloads |

A preset may also set `seed_input` (the sampler node's seed input, `seed` by default; `noise_seed` for
`RandomNoise`) and `comfy_url` (its own ComfyUI; `--comfy-url` still wins).

Each `*_node` entry is `{node: "<id>", input: "<input name>"}`. `sampler_node` and `output_node` are
just the node ID. `export_scale` sets the export resolution in pixels per point, and `mask_feather`
the default mask feather radius in pixels (`--feather` overrides it).

To add another model, copy `workflows/custom_template.json` or drop in its API export, add a preset
block, and run it with `--model <name>`. The bridge code doesn't change.

### Krea 2 Turbo

The `krea_2_turbo` preset runs `workflows/krea_2_turbo_edit.json`, a masked-latent inpaint. Put these
files in ComfyUI's `models/` folder:

| Folder | File | Loaded by |
|---|---|---|
| `diffusion_models/` | `krea2_turbo_bf16.safetensors` | `UNETLoader` |
| `text_encoders/` | `qwen3vl_4b_fp8_scaled.safetensors` | `CLIPLoader`, type `krea2` |
| `vae/` | `qwen_image_vae.safetensors` | `VAELoader` |

The graph scales the artboard to about 1 megapixel, samples only inside the mask (grown by 8 px,
blended with Differential Diffusion) in 8 steps at cfg 1 with euler/simple, then scales the result
back and pastes it through the mask onto the original export. Pixels outside the boxes come back
identical, and the result is the same size as the export. The preset exports at 1 px per point and
feathers the mask by 4 px; `--scale` and `--feather` override both.

If your files have other names, change them in the workflow's loader nodes (`1`, `2` and `3`).

### Ideogram 4.6 dev

The `ideogram_4_6` preset runs `workflows/ideogram_4_6_edit.json`, built from ComfyUI's own Ideogram 4.6
image-edit template without the Magic Prompt LoRA. It needs a ComfyUI that has the `Ideogram 4.6 Snapback`
node (ComfyUI master from 2026-12-09, or 0.48.0 and later); the preset points at `http://127.0.0.1:8188`.
Files in `models/`:

| Folder | File | Loaded by |
|---|---|---|
| `diffusion_models/` | `ideogram_4.6_int8_convrot.safetensors` ([ideogram-ai/Ideogram-4.6-dev-Comfy](https://huggingface.co/ideogram-ai/Ideogram-4.6-dev-Comfy), gated) | `UNETLoader` |
| `text_encoders/` | `qwen3vl_8b_fp8_scaled.safetensors` (the stock Qwen3-VL 8B) | `CLIPLoader`, type `ideogram4` |
| `vae/` | `flux2-vae.safetensors` | `VAELoader` |

The artboard goes in as the reference image, scaled to about 1 megapixel on a 32 px grid. The prompt is the
global prompt plus each region's comment with its normalized box. Sampling is 12 steps of euler with no CFG on
the Ideogram 4 scheduler (mu 1.25, std 2.25, alpha 0.25). `Ideogram 4.6 Snapback` then puts back the pixels the
edit did not change and always keeps the edit inside the mask, and the result is scaled back and pasted through
the mask onto the original export, so pixels outside the boxes come back identical. The seed goes to
`RandomNoise` (`seed_input: noise_seed`). The model is under the Ideogram 4.6 Non-Commercial licence: read it
before using the results commercially.

The same graph, with its nodes titled `vc:image`, `vc:mask`, `vc:prompt`, `vc:sampler` and `vc:output`, is in
`../aistudio/workflows/ideogram_4_6_edit.json`.

## 4. Mark regions in VectorCraft

1. Make a layer whose name starts with `@ai-edit`. Text after it becomes the global style prompt:
   `@ai-edit: clean editorial vector illustration lighting`.
2. Draw rectangles (or any shapes: their bounds count) on it over the areas to change.
3. Write each region's instruction in the shape's **note** (*Window › Attributes*) or its **name**
   in the Layers panel. The note wins when it has both.

Or select objects and run `vc_scripts/tag_edit_bbox.js` (*File › Scripts › Other Script…*). It asks
for an instruction per object and draws the magenta boxes on a non-printing `@ai-edit` layer for you,
in one undo step.

A box that crosses two artboards edits both, each with its own clipped part.

## 5. Run

```sh
python cli.py --dry-run                                  # export + regions + masks into ./out, no ComfyUI
python cli.py --prompt "chrome type, soft rim light"     # the default preset, krea_2_turbo
python cli.py --artboard "Hero Banner" --feather 6 --seed 42
python cli.py --comfy-url http://127.0.0.1:8000          # ComfyUI on another port (default 8188)
python cli.py --trace --trace-preset "Flat Logo"         # vectorize what comes back
```

For each artboard a box touches, the bridge:

1. hides the `@ai-edit` layers, exports the artboard as PNG in memory (`document.export`), and shows them again;
2. writes `out/artboard_<id>.png`, `out/mask_<id>.png` and `out/edit_regions_<id>.json` (artboard-local
   pixel boxes as `bbox_xyxy`, `bbox_xywh` and `bbox_norm`);
3. uploads the PNG and mask to ComfyUI, fills them and the prompts into the preset's workflow, queues it,
   follows progress on the websocket, and downloads the result (`out/result_<id>.png`);
4. opens a fresh control connection (the channel drops an idle socket after 30 s, and a model run
   takes longer) and places it on a new top layer `AI Edit [<preset>] - <artboard> - <timestamp>`, sized exactly to the
   artboard, all in one undo step. With `--trace` it also runs Image Trace and expands the result.

Artboard IDs are `ab_1`, `ab_2`, … by position, since the control channel addresses artboards by index.

## Control-protocol calls the bridge uses

All go over `engine.execute` after `auth`, except `document.inspect` (see `docs/control-protocol.md`):

| Step | Call |
|---|---|
| Read artboards and layers | `document.inspect` |
| Region text | `attributes.info {id}` → `note` |
| Hide/show guides | `layer.setProps {ids, visible}` |
| Export | `document.export {format: "png", artboard, scale}` → `dataBase64` |
| Place | `edit.undoGroup.begin`, `layer.new {name, top}`, `file.place {name, dataBase64, rect}`, `select.set`, `object.setBounds`, `edit.undoGroup.end` |
| Trace | `imageTrace.makeAndExpand {id, preset?}` |

The menu's *Export As…* (`file.exportAs`) opens a dialog, so the bridge calls `document.export` directly.
