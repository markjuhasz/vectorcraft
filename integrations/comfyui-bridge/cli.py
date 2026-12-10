"""vc-comfy: send @ai-edit regions of VectorCraft artboards through a local ComfyUI workflow.

    python cli.py --model ideogram_4_6 --prompt "clean editorial lighting" --trace

See README.md for the setup. Run ``python cli.py --help`` for every option.
"""

from __future__ import annotations

import argparse
import asyncio
import base64
import io
import sys
from datetime import datetime
from pathlib import Path

from PIL import Image

import bbox_processor as bp
from comfy_client import ComfyClient, ComfyError, load_config, load_workflow, patch_workflow, placeholders_in
from vc_client import VectorCraftClient, VectorCraftError, resolve_endpoint

HERE = Path(__file__).resolve().parent


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    p = argparse.ArgumentParser(prog="vc-comfy", description=__doc__.splitlines()[0])
    p.add_argument("--config", default=str(HERE / "config.yaml"))
    p.add_argument("--model", help="preset name from config.yaml (default: its default_preset)")
    p.add_argument("--prompt", help="global style prompt (default: the text after @ai-edit in the layer name)")
    p.add_argument("--artboard", action="append", default=[], help="only these artboards (name, ab_N id or 1-based number); repeatable")
    p.add_argument("--feather", type=float, help="mask feather radius in pixels (default: the preset's mask_feather)")
    p.add_argument("--scale", type=float, help="export pixels per point (default: the preset's export_scale)")
    p.add_argument("--seed", type=int, help="fixed sampler seed")
    p.add_argument("--trace", action="store_true", help="Image Trace the returned art into editable paths")
    p.add_argument("--trace-preset", help="Image Trace preset name (imageTrace.presets)")
    p.add_argument("--out", default="out", help="folder for the PNGs, masks and region JSON (default ./out)")
    p.add_argument("--dry-run", action="store_true", help="export and write regions/masks, but don't call ComfyUI or place anything")
    p.add_argument("--host", default="127.0.0.1")
    p.add_argument("--port", type=int, help="VectorCraft control port (default 7979, or agent-connection.json's)")
    p.add_argument("--token", help="control token (prefer --token-file)")
    p.add_argument("--token-file", help="the file passed to `vectorcraft --control-token-file`")
    p.add_argument("--data-dir", help="portable VectorCraftData folder (or the install folder holding it)")
    p.add_argument("--comfy-url", help="override the preset's or config.yaml's comfy_url")
    return p.parse_args(argv)


def pick_artboards(artboards: list[bp.Artboard], wanted: list[str]) -> set[int]:
    if not wanted:
        return {a.index for a in artboards}
    keep = set()
    for w in wanted:
        hits = [a.index for a in artboards if w in (a.name, a.id) or (w.isdigit() and int(w) == a.index + 1)]
        if not hits:
            raise SystemExit(f"no artboard matches {w!r}; artboards: {', '.join(f'{a.id} {a.name!r}' for a in artboards)}")
        keep.update(hits)
    return keep


def log(msg: str) -> None:
    print(msg, file=sys.stderr, flush=True)


async def run(args: argparse.Namespace) -> int:
    cfg = load_config(Path(args.config))
    preset_name = args.model or cfg.default_preset
    if preset_name not in cfg.presets:
        raise SystemExit(f"unknown preset {preset_name!r}; presets: {', '.join(cfg.presets)}")
    preset = cfg.presets[preset_name]
    workflow = load_workflow(preset, Path(args.config).resolve().parent)
    if not args.dry_run and (todo := placeholders_in(workflow)):
        raise SystemExit(
            f"preset {preset_name!r} is not set up yet: {preset.workflow} still has placeholder values:\n  "
            + "\n  ".join(todo)
            + "\nExport the model's ComfyUI graph in API format and update the node ids in config.yaml (see README)."
        )
    scale = args.scale or preset.export_scale
    feather = args.feather if args.feather is not None else preset.mask_feather
    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)

    endpoint = resolve_endpoint(args.host, args.port, args.token, args.token_file, args.data_dir)
    async with VectorCraftClient(endpoint) as vc:
        doc = await vc.inspect()
        if not doc:
            raise SystemExit("no document is open in VectorCraft")
        artboards = bp.artboards_from_inspect(doc)
        layers = bp.find_edit_layers(doc)
        if not layers:
            raise SystemExit("no layer named @ai-edit: draw rectangles on one (or run vc_scripts/tag_edit_bbox.js)")

        boxes: list[bp.EditBox] = []
        layer_prompt = ""
        for layer in layers:
            leaf_ids = [int(n["id"]) for n in bp._walk(layer.get("children") or []) if n.get("kind") not in ("Layer", "Group", "Clip Group")]
            notes = {i: await vc.note_of(i) for i in leaf_ids}
            boxes += bp.boxes_in_layer(layer, notes)
            layer_prompt = layer_prompt or bp.global_prompt_from_layer_name(str(layer.get("name", "")))
        global_prompt = args.prompt if args.prompt is not None else layer_prompt

        keep = pick_artboards(artboards, args.artboard)
        matched = {i: m for i, m in bp.match_boxes(boxes, artboards).items() if i in keep}
        if not matched:
            raise SystemExit(f"none of the {len(boxes)} @ai-edit boxes overlaps the chosen artboards")

        # Hide the guide layers only for the export, and always show them again.
        hidden = [int(layer["id"]) for layer in layers if layer.get("visible", True)]
        exports: dict[int, bytes] = {}
        await vc.set_visible(hidden, False)
        try:
            for i in matched:
                res = await vc.export_artboard_png(i, scale)
                exports[i] = base64.b64decode(res["dataBase64"])
        finally:
            await vc.set_visible(hidden, True)

        jobs = []
        for i, m in matched.items():
            ab = artboards[i]
            png = exports[i]
            with Image.open(io.BytesIO(png)) as im:
                px_w, px_h = im.size
            regions = bp.build_regions(ab, m, px_w, px_h, preset_name, global_prompt)
            mask = bp.make_mask(regions, feather)
            (out_dir / f"artboard_{ab.id}.png").write_bytes(png)
            mask.save(out_dir / f"mask_{ab.id}.png")
            (out_dir / f"edit_regions_{ab.id}.json").write_text(regions.model_dump_json(indent=2), encoding="utf-8")
            log(f"{ab.id} {ab.name!r}: {len(regions.regions)} region(s) at {px_w}×{px_h} px")
            jobs.append((ab, png, mask, regions))

    if args.dry_run:
        log(f"dry run: wrote {len(jobs)} artboard(s) to {out_dir}/")
        return 0

    async with ComfyClient(args.comfy_url or preset.comfy_url or cfg.comfy_url) as comfy:
        for ab, png, mask, regions in jobs:
            buf = io.BytesIO()
            mask.save(buf, format="PNG")
            base_name = await comfy.upload_image(png, f"vc_{ab.id}.png")
            mask_name = await comfy.upload_image(buf.getvalue(), f"vc_mask_{ab.id}.png") if preset.mask_image_node else None
            wf = patch_workflow(
                workflow,
                preset,
                base_image=base_name,
                mask_image=mask_name,
                regions_json=regions.model_dump_json(),
                combined_prompt=bp.combined_prompt(regions),
                global_prompt=global_prompt,
                seed=args.seed,
            )
            images = await comfy.run(wf, preset.output_node, lambda m, ab=ab: log(f"{ab.id}: {m}"))
            result = images[0]
            (out_dir / f"result_{ab.id}.png").write_bytes(result)

            stamp = datetime.now().strftime("%Y-%m-%d %H:%M:%S")
            layer_name = f"AI Edit [{preset_name}] - {ab.name} - {stamp}"
            r = ab.rect
            # A fresh connection: the control channel drops a socket after 30 s without traffic,
            # and a ComfyUI run takes longer than that.
            async with VectorCraftClient(endpoint) as vc:
                await vc.begin_undo_group(layer_name)
                try:
                    ids = await vc.place_png(f"ai_edit_{ab.id}.png", base64.b64encode(result).decode(), (r.x, r.y, r.width, r.height), layer_name)
                    if args.trace and ids:
                        t = await vc.trace(ids[0], args.trace_preset)
                        log(f"{ab.id}: traced into {t.get('paths')} paths, {t.get('colors')} colours")
                finally:
                    await vc.end_undo_group()
            log(f"{ab.id}: placed on layer {layer_name!r}")
    return 0


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        return asyncio.run(run(args))
    except (VectorCraftError, ComfyError) as e:
        log(f"error: {e}")
        return 1


if __name__ == "__main__":
    sys.exit(main())
