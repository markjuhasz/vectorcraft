"""Async ComfyUI client and workflow patching.

Endpoints used (ComfyUI's server API): ``POST /upload/image``, ``POST /prompt``,
``ws://<host>/ws?clientId=…`` for progress, ``GET /history/<prompt_id>`` and ``GET /view``.
"""

from __future__ import annotations

import asyncio
import copy
import json
import random
import uuid
from pathlib import Path
from typing import Any, Callable

import httpx
import websockets
import yaml
from pydantic import BaseModel, Field

PLACEHOLDER_MARK = "REPLACE_ME"


class ComfyError(RuntimeError):
    pass


class NodeRef(BaseModel):
    """One input of one node in an API-format workflow: ``prompt[node]["inputs"][input]``."""

    node: str
    input: str


class Preset(BaseModel):
    """A model preset from ``config.yaml``. Any mapping left out is not written."""

    description: str = ""
    workflow: str
    base_image_node: NodeRef
    mask_image_node: NodeRef | None = None
    # Receives the regions as JSON text (region_prompt_format: json) or as one combined prompt (text).
    region_prompt_node: NodeRef | None = None
    region_prompt_format: str = "json"
    global_prompt_node: NodeRef | None = None
    # When there is no region node, the global prompt node gets the regions folded into the text.
    fold_regions_into_global: bool = True
    sampler_node: str | None = None
    sampler_overrides: dict[str, Any] = Field(default_factory=dict)
    randomize_seed: bool = True
    # The sampler node's seed input: KSampler calls it `seed`, RandomNoise `noise_seed`.
    seed_input: str = "seed"
    # This preset's ComfyUI, when it is not config.yaml's comfy_url (--comfy-url still wins).
    comfy_url: str | None = None
    output_node: str
    export_scale: float = 2.0
    # Default mask feather radius in export pixels when --feather is not given.
    mask_feather: float = 0.0


class BridgeConfig(BaseModel):
    comfy_url: str = "http://127.0.0.1:8188"
    default_preset: str = "krea_2_turbo"
    presets: dict[str, Preset]


def load_config(path: Path) -> BridgeConfig:
    with open(path, encoding="utf-8") as f:
        return BridgeConfig.model_validate(yaml.safe_load(f))


def load_workflow(preset: Preset, base_dir: Path) -> dict[str, Any]:
    wf_path = (base_dir / preset.workflow).resolve()
    with open(wf_path, encoding="utf-8") as f:
        wf = json.load(f)
    # Comments/metadata keys (starting with "_") are not nodes.
    return {k: v for k, v in wf.items() if not k.startswith("_")}


def placeholders_in(workflow: dict[str, Any]) -> list[str]:
    """Inputs that still hold a REPLACE_ME value: the preset is not set up for a real model yet."""
    out = []
    for nid, node in workflow.items():
        for key, val in (node.get("inputs") or {}).items():
            if isinstance(val, str) and PLACEHOLDER_MARK in val:
                out.append(f"node {nid} ({node.get('class_type')}).{key} = {val}")
    return out


def _set(workflow: dict[str, Any], ref: NodeRef, value: Any) -> None:
    node = workflow.get(ref.node)
    if node is None:
        raise ComfyError(f"workflow has no node {ref.node!r} (check the node ids in config.yaml)")
    node.setdefault("inputs", {})[ref.input] = value


def patch_workflow(
    workflow: dict[str, Any],
    preset: Preset,
    *,
    base_image: str,
    mask_image: str | None,
    regions_json: str,
    combined_prompt: str,
    global_prompt: str,
    seed: int | None = None,
) -> dict[str, Any]:
    """A copy of the workflow with this artboard's images, prompts and seed written in."""
    wf = copy.deepcopy(workflow)
    _set(wf, preset.base_image_node, base_image)
    if preset.mask_image_node and mask_image:
        _set(wf, preset.mask_image_node, mask_image)
    if preset.region_prompt_node:
        _set(wf, preset.region_prompt_node, regions_json if preset.region_prompt_format == "json" else combined_prompt)
    if preset.global_prompt_node:
        text = combined_prompt if (preset.fold_regions_into_global and not preset.region_prompt_node) else global_prompt
        _set(wf, preset.global_prompt_node, text)
    if preset.sampler_node:
        node = wf.get(preset.sampler_node)
        if node is None:
            raise ComfyError(f"workflow has no sampler node {preset.sampler_node!r}")
        inputs = node.setdefault("inputs", {})
        inputs.update(preset.sampler_overrides)
        if seed is not None:
            inputs[preset.seed_input] = seed
        elif preset.randomize_seed and preset.seed_input in inputs:
            inputs[preset.seed_input] = random.randint(0, 2**63 - 1)
    if preset.output_node not in wf:
        raise ComfyError(f"workflow has no output node {preset.output_node!r}")
    return wf


class ComfyClient:
    def __init__(
        self,
        base_url: str = "http://127.0.0.1:8188",
        timeout: float = 600.0,
        *,
        ws_url: str | None = None,
        transport: httpx.AsyncBaseTransport | None = None,
    ):
        self.base_url = base_url.rstrip("/")
        self.ws_url = ws_url or self.base_url.replace("https://", "wss://").replace("http://", "ws://") + "/ws"
        self.client_id = uuid.uuid4().hex
        self.timeout = timeout
        self._http = httpx.AsyncClient(base_url=self.base_url, timeout=60.0, transport=transport)

    async def __aenter__(self) -> "ComfyClient":
        return self

    async def __aexit__(self, *exc: object) -> None:
        await self._http.aclose()

    async def upload_image(self, data: bytes, filename: str) -> str:
        """Upload a PNG to ComfyUI's input folder → the value a LoadImage node takes."""
        try:
            r = await self._http.post(
                "/upload/image",
                files={"image": (filename, data, "image/png")},
                data={"overwrite": "true", "type": "input"},
            )
        except httpx.HTTPError as e:
            raise ComfyError(f"cannot reach ComfyUI at {self.base_url}: {e}") from e
        if r.status_code != 200:
            raise ComfyError(f"upload of {filename} failed: HTTP {r.status_code} {r.text[:300]}")
        info = r.json()
        return f"{info['subfolder']}/{info['name']}" if info.get("subfolder") else info["name"]

    async def run(self, workflow: dict[str, Any], output_node: str, on_progress: Callable[[str], None] | None = None) -> list[bytes]:
        """Queue the workflow, wait for it over the websocket and return the output node's images."""
        say = on_progress or (lambda _m: None)
        async with websockets.connect(f"{self.ws_url}?clientId={self.client_id}", max_size=None) as ws:
            r = await self._http.post("/prompt", json={"prompt": workflow, "client_id": self.client_id})
            if r.status_code != 200:
                raise ComfyError(f"ComfyUI refused the workflow: HTTP {r.status_code} {r.text[:1000]}")
            prompt_id = r.json()["prompt_id"]
            say(f"queued {prompt_id}")
            await asyncio.wait_for(self._wait(ws, prompt_id, say), timeout=self.timeout)
        return await self._outputs(prompt_id, output_node)

    async def _wait(self, ws: Any, prompt_id: str, say: Callable[[str], None]) -> None:
        async for raw in ws:
            if isinstance(raw, bytes):
                continue  # binary preview frames
            msg = json.loads(raw)
            data = msg.get("data") or {}
            if data.get("prompt_id") not in (None, prompt_id):
                continue
            kind = msg.get("type")
            if kind == "progress":
                say(f"step {data.get('value')}/{data.get('max')}")
            elif kind == "execution_error":
                raise ComfyError(f"ComfyUI failed in node {data.get('node_id')} ({data.get('node_type')}): {data.get('exception_message')}")
            elif kind == "execution_interrupted":
                raise ComfyError("ComfyUI run was interrupted")
            elif kind == "executing" and data.get("node") is None and data.get("prompt_id") == prompt_id:
                return
            elif kind == "execution_success" and data.get("prompt_id") == prompt_id:
                return

    async def _outputs(self, prompt_id: str, output_node: str, attempts: int = 40, delay: float = 0.25) -> list[bytes]:
        # ComfyUI sends `execution_success` / `executing: null` just before it records the run in
        # /history, so the entry can be missing for a moment: poll briefly before giving up.
        images: list[dict[str, Any]] = []
        for attempt in range(attempts):
            r = await self._http.get(f"/history/{prompt_id}")
            r.raise_for_status()
            entry = r.json().get(prompt_id) or {}
            images = ((entry.get("outputs") or {}).get(output_node) or {}).get("images") or []
            if images or (entry.get("status") or {}).get("completed"):
                break
            if attempt + 1 < attempts:
                await asyncio.sleep(delay)
        if not images:
            raise ComfyError(f"output node {output_node} produced no images")
        out = []
        for img in images:
            v = await self._http.get("/view", params={"filename": img["filename"], "subfolder": img.get("subfolder", ""), "type": img.get("type", "output")})
            v.raise_for_status()
            out.append(v.content)
        return out
