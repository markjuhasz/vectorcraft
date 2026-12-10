import numpy as np

import bbox_processor as bp


def ab(i, x, y, w, h, name=None):
    return bp.Artboard(index=i, id=f"ab_{i + 1}", name=name or f"A{i + 1}", rect=bp.Rect(x=x, y=y, width=w, height=h))


def box(nid, x, y, w, h, comment="c"):
    return bp.EditBox(node_id=nid, comment=comment, rect=bp.Rect(x=x, y=y, width=w, height=h))


def test_box_over_two_artboards_is_clipped_into_each():
    boards = [ab(0, 0, 0, 100, 100), ab(1, 120, 0, 100, 100)]
    m = bp.match_boxes([box(1, 80, 10, 60, 20)], boards)
    assert set(m) == {0, 1}
    (_, left), = m[0]
    (_, right), = m[1]
    assert left.x1 <= 100 and right.x >= 120, "each part stays inside its own artboard"


def test_box_outside_every_artboard_matches_nothing():
    assert bp.match_boxes([box(1, 500, 500, 10, 10)], [ab(0, 0, 0, 100, 100)]) == {}


def test_regions_are_artboard_local_and_scaled():
    board = ab(0, 1000, 500, 200, 100)
    m = bp.match_boxes([box(1, 1050, 525, 50, 25)], [board])[0]
    r = bp.build_regions(board, m, 400, 200, "p", "g").regions[0]
    # The page offset is gone and the box doubles with the 2x export.
    assert r.bbox_xyxy == [100, 50, 200, 100]
    assert r.bbox_xywh[2:] == [100, 50]
    assert all(0 <= v <= 1 for v in r.bbox_norm)


def test_overhanging_box_is_clamped_to_the_export():
    board = ab(0, 0, 0, 100, 100)
    m = bp.match_boxes([box(1, -50, -50, 100, 100)], [board])[0]
    x0, y0, x1, y1 = bp.build_regions(board, m, 333, 333, "p", "").regions[0].bbox_xyxy
    assert x0 == 0 and y0 == 0 and x1 <= 333 and y1 <= 333


def test_mask_is_white_inside_regions_only():
    board = ab(0, 0, 0, 100, 100)
    m = bp.match_boxes([box(1, 10, 10, 20, 20)], [board])[0]
    regions = bp.build_regions(board, m, 100, 100, "p", "")
    a = np.asarray(bp.make_mask(regions))
    assert a.shape == (100, 100)
    assert a[20, 20] == 255 and a[80, 80] == 0
    assert a[10:30, 10:30].min() == 255


def test_feather_softens_the_mask_edge():
    board = ab(0, 0, 0, 100, 100)
    regions = bp.build_regions(board, bp.match_boxes([box(1, 30, 30, 40, 40)], [board])[0], 100, 100, "p", "")
    hard = np.asarray(bp.make_mask(regions))
    soft = np.asarray(bp.make_mask(regions, feather=4))
    assert soft[50, 26] > hard[50, 26], "feathering spreads outside the box"
    assert soft[50, 31] < 255


def test_global_prompt_from_layer_name():
    assert bp.global_prompt_from_layer_name("@ai-edit") == ""
    assert bp.global_prompt_from_layer_name("@ai-edit: neon poster") == "neon poster"
    assert bp.global_prompt_from_layer_name("@AI-EDIT - chrome") == "chrome"


def test_boxes_take_their_note_before_their_name():
    layer = {
        "id": 1,
        "kind": "Layer",
        "name": "@ai-edit",
        "children": [
            {"id": 2, "kind": "Rectangle", "name": "headline", "bounds": {"x": 0, "y": 0, "width": 10, "height": 10}},
            {"id": 3, "kind": "Rectangle", "name": "<Rectangle>", "bounds": {"x": 0, "y": 0, "width": 10, "height": 10}},
            {"id": 4, "kind": "Group", "name": "g", "bounds": {"x": 0, "y": 0, "width": 9, "height": 9}, "children": [
                {"id": 5, "kind": "Path", "name": "lamp", "bounds": {"x": 1, "y": 1, "width": 2, "height": 2}},
            ]},
        ],
    }
    got = {b.node_id: b.comment for b in bp.boxes_in_layer(layer, {2: "Change headline to NEON 2026"})}
    assert got == {2: "Change headline to NEON 2026", 3: "", 5: "lamp"}


def test_ideogram_boxes_are_y_first_on_a_1000_grid_and_prompts_use_words():
    from bbox_processor import Artboard, EditBox, Rect, build_regions, combined_prompt, grid_box

    ab = Artboard(index=0, id="ab_1", name="A", rect=Rect(x=0, y=0, width=200, height=100))
    box = EditBox(node_id=1, comment="a kite", rect=Rect(x=150, y=10, width=40, height=30))
    r = build_regions(ab, [(box, box.rect)], 400, 200, "ideogram_4_6", "")
    assert r.regions[0].bbox_ideogram == [100, 750, 400, 950]
    assert combined_prompt(r) == "In the top right area: a kite"
    assert grid_box((0, 0, 1, 1), 2000, 2000) == [0, 0, 1, 1]
