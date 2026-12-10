"""Pure geometry for the bridge: @ai-edit boxes → per-artboard regions, JSON and masks.

Nothing here talks to VectorCraft or ComfyUI, so it is unit-tested directly (``tests/``).
Coordinates follow VectorCraft's page space: points, x right, y down (``document.inspect``).
"""

from __future__ import annotations

import re
from typing import Any, Iterable

import numpy as np
from PIL import Image, ImageFilter
from pydantic import BaseModel, Field

EDIT_LAYER_PREFIX = "@ai-edit"


class Rect(BaseModel):
    x: float
    y: float
    width: float
    height: float

    @property
    def x1(self) -> float:
        return self.x + self.width

    @property
    def y1(self) -> float:
        return self.y + self.height

    def intersect(self, other: "Rect") -> "Rect | None":
        """The overlap of two boxes, or None when they only touch or are apart."""
        x0, y0 = max(self.x, other.x), max(self.y, other.y)
        x1, y1 = min(self.x1, other.x1), min(self.y1, other.y1)
        if x1 <= x0 or y1 <= y0:
            return None
        return Rect(x=x0, y=y0, width=x1 - x0, height=y1 - y0)


class Artboard(BaseModel):
    index: int
    id: str
    name: str
    rect: Rect


class EditBox(BaseModel):
    """One rectangle drawn on an @ai-edit layer, with its per-region instruction."""

    node_id: int
    comment: str
    rect: Rect


class EditLayer(BaseModel):
    layer_id: int
    name: str
    global_prompt: str = ""
    boxes: list[EditBox] = Field(default_factory=list)


class Region(BaseModel):
    id: str
    comment: str
    bbox_xyxy: list[int]
    bbox_xywh: list[int]
    bbox_norm: list[float]
    # Ideogram's convention: [y_min, x_min, y_max, x_max], integers on a 0-1000 grid of the image,
    # rounded outwards (the same as the app's crates/comfy/src/layout.rs).
    bbox_ideogram: list[int]


class EditRegions(BaseModel):
    artboard_id: str
    artboard_name: str
    model_preset: str
    resolution: dict[str, int]
    global_prompt: str
    regions: list[Region]


# -- reading the document -------------------------------------------------------------------------


def artboards_from_inspect(doc: dict[str, Any]) -> list[Artboard]:
    """Artboards from ``document.inspect``. They are addressed by index there; ``id`` is ``ab_<n>``, 1-based."""
    out = []
    for i, a in enumerate(doc.get("artboards") or []):
        out.append(
            Artboard(
                index=i,
                id=f"ab_{i + 1}",
                name=a.get("name") or f"Artboard {i + 1}",
                rect=Rect(x=a["x"], y=a["y"], width=a["width"], height=a["height"]),
            )
        )
    return out


def global_prompt_from_layer_name(name: str) -> str:
    """``@ai-edit``, ``@ai-edit: neon poster``, ``@ai-edit - neon poster`` or ``@ai-edit neon poster`` → the style text."""
    rest = name[len(EDIT_LAYER_PREFIX):] if name.lower().startswith(EDIT_LAYER_PREFIX) else ""
    return re.sub(r"^[\s:\-–—|]+", "", rest).strip()


def _is_unnamed(name: str) -> bool:
    # document.inspect shows an unnamed object by its kind in angle brackets, e.g. "<Rectangle>".
    return not name or (name.startswith("<") and name.endswith(">"))


def _walk(nodes: Iterable[dict[str, Any]]) -> Iterable[dict[str, Any]]:
    for n in nodes:
        yield n
        yield from _walk(n.get("children") or [])


def find_edit_layers(doc: dict[str, Any]) -> list[dict[str, Any]]:
    """Every layer or sublayer whose name starts with ``@ai-edit`` (case-insensitive)."""
    return [
        n
        for n in _walk(doc.get("layers") or [])
        if n.get("kind") == "Layer" and str(n.get("name", "")).lower().startswith(EDIT_LAYER_PREFIX)
    ]


def boxes_in_layer(layer: dict[str, Any], notes: dict[int, str]) -> list[EditBox]:
    """The leaf objects of an @ai-edit layer as edit boxes, by their bounds.

    The instruction is the object's note (Attributes panel) when it has one, else its name. An object
    with neither still edits its area, guided by the global prompt alone.
    """
    out = []
    for n in _walk(layer.get("children") or []):
        if n.get("kind") in ("Layer", "Group", "Clip Group") or not n.get("bounds"):
            continue
        b = n["bounds"]
        if b["width"] <= 0 or b["height"] <= 0:
            continue
        name = str(n.get("name", ""))
        comment = (notes.get(int(n["id"])) or "").strip() or ("" if _is_unnamed(name) else name)
        out.append(EditBox(node_id=int(n["id"]), comment=comment, rect=Rect(**b)))
    return out


# -- matching and normalising ---------------------------------------------------------------------


def match_boxes(boxes: list[EditBox], artboards: list[Artboard]) -> dict[int, list[tuple[EditBox, Rect]]]:
    """Artboard index → the boxes overlapping it, each clipped to the artboard (AABB test).

    A box over two artboards edits both, each with its own clipped part.
    """
    out: dict[int, list[tuple[EditBox, Rect]]] = {}
    for ab in artboards:
        for box in boxes:
            clipped = box.rect.intersect(ab.rect)
            if clipped is not None:
                out.setdefault(ab.index, []).append((box, clipped))
    return out


def to_pixels(clipped: Rect, artboard: Rect, px_w: int, px_h: int) -> tuple[int, int, int, int]:
    """A clipped page-space box → artboard-local pixel box ``(x0, y0, x1, y1)`` in the exported PNG.

    local = page - artboard origin, clamped to the artboard, then scaled to the PNG's size. The
    corners round outwards so a box never loses its edge pixels.
    """
    sx, sy = px_w / artboard.width, px_h / artboard.height
    lx0 = min(max(clipped.x - artboard.x, 0.0), artboard.width)
    ly0 = min(max(clipped.y - artboard.y, 0.0), artboard.height)
    lx1 = min(max(clipped.x1 - artboard.x, 0.0), artboard.width)
    ly1 = min(max(clipped.y1 - artboard.y, 0.0), artboard.height)
    x0, y0 = int(np.floor(lx0 * sx + 1e-9)), int(np.floor(ly0 * sy + 1e-9))
    x1, y1 = int(np.ceil(lx1 * sx - 1e-9)), int(np.ceil(ly1 * sy - 1e-9))
    return (max(0, x0), max(0, y0), min(px_w, x1), min(px_h, y1))


def build_regions(
    artboard: Artboard,
    matched: list[tuple[EditBox, Rect]],
    px_w: int,
    px_h: int,
    model_preset: str,
    global_prompt: str,
) -> EditRegions:
    regions = []
    for n, (box, clipped) in enumerate(matched, start=1):
        x0, y0, x1, y1 = to_pixels(clipped, artboard.rect, px_w, px_h)
        if x1 <= x0 or y1 <= y0:
            continue
        regions.append(
            Region(
                id=f"region_{n}",
                comment=box.comment,
                bbox_xyxy=[x0, y0, x1, y1],
                bbox_xywh=[x0, y0, x1 - x0, y1 - y0],
                bbox_norm=[round(x0 / px_w, 4), round(y0 / px_h, 4), round(x1 / px_w, 4), round(y1 / px_h, 4)],
                bbox_ideogram=grid_box((x0, y0, x1, y1), px_w, px_h),
            )
        )
    return EditRegions(
        artboard_id=artboard.id,
        artboard_name=artboard.name,
        model_preset=model_preset,
        resolution={"width": px_w, "height": px_h},
        global_prompt=global_prompt,
        regions=regions,
    )


def make_mask(regions: EditRegions, feather: float = 0.0) -> Image.Image:
    """Grayscale mask the size of the export: 255 inside every region, 0 outside, optionally feathered."""
    w, h = regions.resolution["width"], regions.resolution["height"]
    a = np.zeros((h, w), dtype=np.uint8)
    for r in regions.regions:
        x0, y0, x1, y1 = r.bbox_xyxy
        a[y0:y1, x0:x1] = 255
    img = Image.fromarray(a, mode="L")
    if feather > 0:
        img = img.filter(ImageFilter.GaussianBlur(radius=feather))
    return img


def grid_box(px: tuple[int, int, int, int], w: int, h: int) -> list[int]:
    """[x0, y0, x1, y1] pixels of a w x h image -> Ideogram's [y_min, x_min, y_max, x_max] on 0-1000."""
    import math

    x0, y0, x1, y1 = px
    lo = lambda v, size: min(999, max(0, math.floor(v * 1000 / max(size, 1) + 1e-9)))  # noqa: E731
    hi = lambda v, size: min(1000, max(1, math.ceil(v * 1000 / max(size, 1) - 1e-9)))  # noqa: E731
    ymin, xmin = lo(y0, h), lo(x0, w)
    return [ymin, xmin, max(hi(y1, h), ymin + 1), max(hi(x1, w), xmin + 1)]


def place_words(r: Region) -> str:
    """Where a region sits, in words: a model reads these, never guesses from numbers."""
    ymin, xmin, ymax, xmax = r.bbox_ideogram
    third = lambda v: 0 if v < 1 / 3 else (1 if v < 2 / 3 else 2)  # noqa: E731
    cy, cx = (ymin + ymax) / 2000, (xmin + xmax) / 2000
    names = ["top left", "top", "top right", "left", "centre", "right", "bottom left", "bottom", "bottom right"]
    return names[third(cy) * 3 + third(cx)]


def combined_prompt(regions: EditRegions) -> str:
    """One text prompt for models without per-region prompting: the global style, then each region's ask
    with where it is in words. No coordinates: an x-first 0-1 box in a prompt reads as Ideogram's
    y-first 0-1000 grid turned on its side."""
    parts = [regions.global_prompt] if regions.global_prompt else []
    parts += [f"In the {place_words(r)} area: {r.comment}" for r in regions.regions if r.comment]
    return "\n".join(parts)
