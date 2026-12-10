"""The whole CLI run against a fake VectorCraft control server and a fake ComfyUI."""

import asyncio
import base64
import io
import json
import shutil
from pathlib import Path

import httpx
import pytest
import websockets
from PIL import Image

import cli
import comfy_client

HERE = Path(__file__).resolve().parent.parent
TOKEN = "f" * 64


def png(w, h, color):
    buf = io.BytesIO()
    Image.new("RGB", (w, h), color).save(buf, format="PNG")
    return buf.getvalue()


DOC = {
    "artboards": [
        {"name": "Hero Banner", "x": 0, "y": 0, "width": 200, "height": 100},
        {"name": "Square", "x": 300, "y": 0, "width": 100, "height": 100},
        {"name": "Untouched", "x": 0, "y": 500, "width": 100, "height": 100},
    ],
    "layers": [
        {"id": 10, "kind": "Layer", "name": "@ai-edit: editorial lighting", "visible": True, "children": [
            {"id": 11, "kind": "Rectangle", "name": "<Rectangle>", "bounds": {"x": 20, "y": 10, "width": 40, "height": 40}},
            {"id": 12, "kind": "Rectangle", "name": "spans", "bounds": {"x": 180, "y": 20, "width": 160, "height": 30}},
        ]},
        {"id": 1, "kind": "Layer", "name": "Art", "visible": True, "children": []},
    ],
}


class FakeVectorCraft:
    def __init__(self):
        self.calls = []
        self.visible = {10: True}
        self.exported_with_guides_visible = []

    async def handle(self, r, w):
        auth = json.loads(await r.readline())
        ok = auth["method"] == "auth" and auth["params"]["token"] == TOKEN
        w.write((json.dumps({"id": "auth", "ok": ok, "result": {"authenticated": ok}}) + "\n").encode())
        await w.drain()
        while line := await r.readline():
            req = json.loads(line)
            result = self.answer(req["method"], req.get("params") or {})
            w.write((json.dumps({"id": req["id"], "ok": True, "result": result}) + "\n").encode())
            await w.drain()

    def answer(self, method, p):
        if method == "document.inspect":
            return DOC
        cmd, params = p["command"], p["params"]
        self.calls.append((cmd, params))
        if cmd == "attributes.info":
            return {"note": "Replace lamp with glowing globe" if params["id"] == 11 else ""}
        if cmd == "layer.setProps":
            for i in params["ids"]:
                self.visible[i] = params["visible"]
            return {}
        if cmd == "document.export":
            self.exported_with_guides_visible.append(self.visible[10])
            ab = DOC["artboards"][params["artboard"]]
            s = params["scale"]
            return {"dataBase64": base64.b64encode(png(int(ab["width"] * s), int(ab["height"] * s), "white")).decode()}
        if cmd == "file.place":
            return {"ids": [100 + len(self.calls)]}
        if cmd == "layer.new":
            return {"id": 99}
        return {}


class FakeComfy:
    def __init__(self):
        self.prompts = []
        self.uploads = []
        self.queued = asyncio.Queue()

    async def http(self, request: httpx.Request) -> httpx.Response:
        path = request.url.path
        if path == "/upload/image":
            name = "upload_%d.png" % len(self.uploads)
            self.uploads.append(name)
            return httpx.Response(200, json={"name": name, "subfolder": "", "type": "input"})
        if path == "/prompt":
            body = json.loads(request.content)
            pid = "p%d" % len(self.prompts)
            self.prompts.append(body["prompt"])
            await self.queued.put(pid)
            return httpx.Response(200, json={"prompt_id": pid})
        if path.startswith("/history/"):
            pid = path.rsplit("/", 1)[1]
            return httpx.Response(200, json={pid: {"outputs": {"10": {"images": [{"filename": "o.png", "subfolder": "", "type": "output"}]}}}})
        if path == "/view":
            return httpx.Response(200, content=png(8, 8, "red"))
        return httpx.Response(404)

    async def ws(self, conn):
        pid = await self.queued.get()
        await conn.send(json.dumps({"type": "progress", "data": {"value": 1, "max": 2, "prompt_id": pid}}))
        await conn.send(json.dumps({"type": "executing", "data": {"node": None, "prompt_id": pid}}))
        await asyncio.sleep(0.05)


def ready_config(tmp_path):
    """A copy of the shipped config whose workflows have a model name filled in."""
    shutil.copytree(HERE / "workflows", tmp_path / "workflows")
    for f in (tmp_path / "workflows").glob("*.json"):
        f.write_text(f.read_text().replace("REPLACE_ME_", "test_"))
    shutil.copy(HERE / "config.yaml", tmp_path / "config.yaml")
    return tmp_path / "config.yaml"


def test_full_round_trip(tmp_path, monkeypatch):
    async def go():
        vc, comfy = FakeVectorCraft(), FakeComfy()
        server = await asyncio.start_server(vc.handle, "127.0.0.1", 0)
        port = server.sockets[0].getsockname()[1]
        ws_server = await websockets.serve(comfy.ws, "127.0.0.1", 0)
        ws_port = ws_server.sockets[0].getsockname()[1]
        monkeypatch.setattr(
            cli, "ComfyClient",
            lambda url: comfy_client.ComfyClient(url, ws_url=f"ws://127.0.0.1:{ws_port}/ws", transport=httpx.MockTransport(comfy.http)),
        )
        args = cli.parse_args([
            "--config", str(ready_config(tmp_path)), "--model", "ideogram_4_6", "--port", str(port), "--token", TOKEN,
            "--out", str(tmp_path / "out"), "--trace", "--seed", "7",
        ])
        async with server:
            await cli.run(args)
        ws_server.close()
        return vc, comfy

    vc, comfy = asyncio.run(go())
    out = tmp_path / "out"

    # Two artboards touched by boxes, the third left alone.
    assert sorted(p.name for p in out.glob("edit_regions_*.json")) == ["edit_regions_ab_1.json", "edit_regions_ab_2.json"]
    hero = json.loads((out / "edit_regions_ab_1.json").read_text())
    assert hero["global_prompt"] == "editorial lighting"
    assert hero["resolution"] == {"width": 400, "height": 200}
    assert [r["comment"] for r in hero["regions"]] == ["Replace lamp with glowing globe", "spans"]

    # Guides were hidden for every export and shown again after.
    assert vc.exported_with_guides_visible == [False, False]
    assert vc.visible[10] is True

    # The prompt reached the workflow, with the seed.
    wf = comfy.prompts[0]
    assert "Replace lamp" in wf["4"]["inputs"]["text"] and wf["7"]["inputs"]["seed"] == 7
    assert wf["2"]["inputs"]["image"] != wf["3"]["inputs"]["image"]

    # Each result was placed inside one undo group, on its own layer, then traced.
    cmds = [c for c, _ in vc.calls]
    first = cmds.index("edit.undoGroup.begin")
    assert cmds[first:first + 6] == ["edit.undoGroup.begin", "layer.new", "file.place", "select.set", "object.setBounds", "imageTrace.makeAndExpand"]
    assert cmds.count("edit.undoGroup.begin") == cmds.count("edit.undoGroup.end") == 2
    layer = next(p for c, p in vc.calls if c == "layer.new")
    assert layer["name"].startswith("AI Edit [ideogram_4_6] - Hero Banner - ")
    bounds = next(p for c, p in vc.calls if c == "object.setBounds")
    assert (bounds["width"], bounds["height"]) == (200, 100)


def test_placeholder_workflow_is_refused(tmp_path):
    args = cli.parse_args(["--config", str(HERE / "config.yaml"), "--model", "ideogram_4_6", "--token", TOKEN, "--port", "1"])
    with pytest.raises(SystemExit, match="placeholder"):
        asyncio.run(cli.run(args))
