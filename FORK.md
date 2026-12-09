# About this fork

This fork adds two things on top of official VectorCraft, kept apart so `git rebase upstream/main` stays easy:

- **ComfyUI bounding-box edit bridge**: `integrations/comfyui-bridge/` (Python, outside the Rust
  workspace). See [its README](integrations/comfyui-bridge/README.md).
- **Artboard tool gutter snapping**: the `gutter` option of the Artboard tool (Shift+O). With Smart
  Guides on, a moved or resized artboard snaps to sit exactly that far from a neighbouring artboard.
  The Control bar and Properties show a Gutter field while the tool is active. The code is in
  `crates/tools/src/xform/artboard/gutter.rs` and `crates/ui-egui/src/panels/artboards/gutter.rs`, with
  short hooks marked `Fork hook` in `crates/tools/src/xform/artboard.rs` and
  `crates/ui-egui/src/panels/artboards.rs`.

The rest of the Artboard tool (drag to create with a size readout, 8 handles, Shift/Alt resizing,
moving with artwork, Alt-drag duplicate, Smart Guide snapping, renaming on the canvas, and the Control
bar with presets, orientation, X/Y/W/H, Rearrange and Delete) is upstream VectorCraft's own.

## Keeping up with upstream

```sh
git remote add upstream https://github.com/storytold/vectorcraft.git   # once
scripts/sync_upstream.sh                                               # fetch, move upstream-main, rebase, cargo check, bridge tests
git push --force-with-lease origin feat/artboard-tool-and-comfy-bridge
```

`upstream-main` mirrors `upstream/main`. Never commit to it. If the rebase stops on a conflict, it
will almost always be in one of the marked hooks: keep upstream's side and add the hook line back.
