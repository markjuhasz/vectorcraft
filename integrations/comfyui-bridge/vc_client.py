"""Async client for VectorCraft's loopback control channel.

The protocol is documented in ``docs/control-protocol.md`` (methods in
``crates/ui-egui/src/control.rs``): newline-delimited JSON over TCP, one request per line.
Each connection authenticates first with ``{"method": "auth", "params": {"token": ...}}``.
Engine commands run through ``engine.execute {command, params}``.

Token lookup order (first hit wins):

1. an explicit ``token`` / ``token_file`` argument (the CLI's ``--token`` / ``--token-file``);
2. ``VECTORCRAFT_CONTROL_TOKEN`` / ``VECTORCRAFT_CONTROL_TOKEN_FILE`` (the variables the app itself reads
   for ``--control``);
3. unless ``VECTORCRAFT_NO_PREFS`` is set: ``agent-connection.json`` / ``agent-control.token`` in the
   settings folder (``VECTORCRAFT_CONFIG_DIR``, a portable ``VectorCraftData`` folder given with
   ``--data-dir``, or the platform folder). ``agent-connection.json`` also names the port the open
   window listens on when agents are allowed (Preferences > AI Integrations).
"""

from __future__ import annotations

import asyncio
import itertools
import json
import os
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any

TOKEN_FILE_NAME = "agent-control.token"
CONNECTION_FILE_NAME = "agent-connection.json"
PORTABLE_DATA_DIR = "VectorCraftData"
# The app refuses a line longer than 4 MiB; exported PNGs come back base64-encoded inside one reply,
# so the reader's limit has to be far above that.
READ_LIMIT = 512 * 1024 * 1024


class VectorCraftError(RuntimeError):
    """An error reply from VectorCraft, or a connection/auth failure."""


@dataclass
class Endpoint:
    host: str
    port: int
    token: str


def platform_settings_dir(env: dict[str, str] | None = None, os_name: str | None = None) -> Path | None:
    """The folder VectorCraft keeps its settings in (mirrors ``apps/vectorcraft/src/profile.rs``)."""
    env = dict(os.environ) if env is None else env
    os_name = os_name or sys.platform
    if env.get("VECTORCRAFT_CONFIG_DIR"):
        return Path(env["VECTORCRAFT_CONFIG_DIR"])
    if os_name == "darwin":
        return Path(env["HOME"]) / "Library/Application Support/VectorCraft" if env.get("HOME") else None
    if os_name.startswith("win"):
        return Path(env["APPDATA"]) / "VectorCraft" if env.get("APPDATA") else None
    base = env.get("XDG_CONFIG_HOME") or (str(Path(env["HOME"]) / ".config") if env.get("HOME") else None)
    return Path(base) / "vectorcraft" if base else None


def settings_dirs(data_dir: str | None = None, env: dict[str, str] | None = None) -> list[Path]:
    """Candidate settings folders, most specific first. Empty with ``VECTORCRAFT_NO_PREFS``."""
    env = dict(os.environ) if env is None else env
    if env.get("VECTORCRAFT_NO_PREFS"):
        return []
    out: list[Path] = []
    if data_dir:
        p = Path(data_dir).expanduser()
        # Accept either the VectorCraftData folder itself or the install folder that holds it.
        out.append(p / PORTABLE_DATA_DIR if (p / PORTABLE_DATA_DIR).is_dir() else p)
    plat = platform_settings_dir(env)
    if plat:
        out.append(plat)
    return out


def _read_token(path: Path) -> str:
    token = path.read_text(encoding="utf-8").strip()
    if not token:
        raise VectorCraftError(f"control token file {path} is empty")
    return token


def resolve_endpoint(
    host: str = "127.0.0.1",
    port: int | None = None,
    token: str | None = None,
    token_file: str | None = None,
    data_dir: str | None = None,
    env: dict[str, str] | None = None,
) -> Endpoint:
    """Work out where to connect and which token to send (see the module docs for the order)."""
    env = dict(os.environ) if env is None else env
    if token is None and token_file:
        token = _read_token(Path(token_file).expanduser())
    if token is None and env.get("VECTORCRAFT_CONTROL_TOKEN"):
        token = env["VECTORCRAFT_CONTROL_TOKEN"].strip()
    if token is None and env.get("VECTORCRAFT_CONTROL_TOKEN_FILE"):
        token = _read_token(Path(env["VECTORCRAFT_CONTROL_TOKEN_FILE"]).expanduser())
    for d in settings_dirs(data_dir, env):
        conn = d / CONNECTION_FILE_NAME
        if conn.is_file():
            try:
                info = json.loads(conn.read_text(encoding="utf-8"))
            except (OSError, ValueError):
                info = {}
            if port is None and isinstance(info.get("port"), int):
                port = info["port"]
            tf = info.get("tokenFile") or info.get("token_file")
            if token is None and isinstance(tf, str) and Path(tf).is_file():
                token = _read_token(Path(tf))
        if token is None and (d / TOKEN_FILE_NAME).is_file():
            token = _read_token(d / TOKEN_FILE_NAME)
        if token is not None and port is not None:
            break
    if token is None:
        hint = " (VECTORCRAFT_NO_PREFS is set, so the settings folder is not read)" if env.get("VECTORCRAFT_NO_PREFS") else ""
        raise VectorCraftError(
            "no VectorCraft control token: pass --token-file (the file given to `vectorcraft --control-token-file`), "
            f"set VECTORCRAFT_CONTROL_TOKEN(_FILE), or let agents use the open window{hint}"
        )
    return Endpoint(host=host, port=port if port is not None else 7979, token=token)


class VectorCraftClient:
    """One authenticated connection. Requests are sent one at a time, in order."""

    def __init__(self, endpoint: Endpoint, timeout: float = 90.0):
        self.endpoint = endpoint
        self.timeout = timeout
        self._reader: asyncio.StreamReader | None = None
        self._writer: asyncio.StreamWriter | None = None
        self._ids = itertools.count(1)
        self._lock = asyncio.Lock()

    async def __aenter__(self) -> "VectorCraftClient":
        await self.connect()
        return self

    async def __aexit__(self, *exc: object) -> None:
        await self.close()

    async def connect(self) -> None:
        ep = self.endpoint
        try:
            self._reader, self._writer = await asyncio.wait_for(
                asyncio.open_connection(ep.host, ep.port, limit=READ_LIMIT), timeout=10
            )
        except (OSError, asyncio.TimeoutError) as e:
            raise VectorCraftError(f"cannot reach VectorCraft at {ep.host}:{ep.port} (is it running with --control {ep.port}?): {e}") from e
        # The app closes a connection that hasn't authenticated within 10 s, so do it first.
        reply = await self._roundtrip({"id": "auth", "method": "auth", "params": {"token": ep.token}})
        if not reply.get("ok"):
            raise VectorCraftError(f"VectorCraft refused the control token: {reply.get('error')}")

    async def close(self) -> None:
        if self._writer is not None:
            self._writer.close()
            try:
                await self._writer.wait_closed()
            except OSError:
                pass
        self._reader = self._writer = None

    async def _roundtrip(self, msg: dict[str, Any]) -> dict[str, Any]:
        if self._reader is None or self._writer is None:
            raise VectorCraftError("not connected")
        async with self._lock:
            self._writer.write((json.dumps(msg, separators=(",", ":")) + "\n").encode())
            await self._writer.drain()
            line = await asyncio.wait_for(self._reader.readline(), timeout=self.timeout)
        if not line:
            raise VectorCraftError("VectorCraft closed the connection")
        return json.loads(line)

    async def request(self, method: str, params: dict[str, Any] | None = None) -> Any:
        """Send one request and return its ``result``, raising on an error reply."""
        msg_id = next(self._ids)
        reply = await self._roundtrip({"id": msg_id, "method": method, "params": params or {}})
        if reply.get("id") != msg_id:
            raise VectorCraftError(f"reply out of order: expected id {msg_id}, got {reply.get('id')}")
        if not reply.get("ok"):
            raise VectorCraftError(f"{method} failed: {reply.get('error')}")
        return reply.get("result")

    async def execute(self, command: str, params: dict[str, Any] | None = None) -> Any:
        """Run an engine or UI command (``engine.execute``)."""
        return await self.request("engine.execute", {"command": command, "params": params or {}})

    # -- higher-level helpers used by the bridge -------------------------------------------------

    async def inspect(self) -> dict[str, Any]:
        """``document.inspect``: layer tree (nodes with id, name, kind, visible, bounds) and artboards."""
        return await self.request("document.inspect", {})

    async def note_of(self, node_id: int) -> str:
        """An object's Attributes-panel note (``attributes.info``)."""
        info = await self.execute("attributes.info", {"id": node_id})
        return (info or {}).get("note") or ""

    async def set_visible(self, layer_ids: list[int], visible: bool) -> None:
        if layer_ids:
            await self.execute("layer.setProps", {"ids": layer_ids, "visible": visible})

    async def export_artboard_png(self, index: int, scale: float, include_fill: bool = True) -> dict[str, Any]:
        """Render one artboard to PNG in memory (``document.export`` without a path → ``dataBase64``)."""
        return await self.execute(
            "document.export",
            {"format": "png", "artboard": index, "scale": scale, "includeArtboardFill": include_fill},
        )

    async def begin_undo_group(self, label: str) -> None:
        await self.execute("edit.undoGroup.begin", {"label": label})

    async def end_undo_group(self) -> None:
        await self.execute("edit.undoGroup.end", {})

    async def place_png(self, name: str, data_b64: str, rect: tuple[float, float, float, float], layer_name: str) -> list[int]:
        """Place a PNG on a new top layer, filling ``rect`` (x, y, width, height in points, y down)."""
        await self.execute("layer.new", {"name": layer_name, "top": True})
        placed = await self.execute("file.place", {"name": name, "dataBase64": data_b64, "rect": list(rect), "link": False})
        ids = [int(i) for i in (placed or {}).get("ids", [])]
        if ids:
            # file.place keeps the aspect ratio inside rect; pin the bounds exactly to the artboard.
            await self.execute("select.set", {"ids": ids})
            x, y, w, h = rect
            await self.execute("object.setBounds", {"x": x, "y": y, "width": w, "height": h, "reference": 0})
        return ids

    async def trace(self, image_id: int, preset: str | None = None) -> dict[str, Any]:
        """Image Trace the placed image and expand it into editable paths."""
        params: dict[str, Any] = {"id": image_id}
        if preset:
            params["preset"] = preset
        return await self.execute("imageTrace.makeAndExpand", params)
