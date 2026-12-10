"""The shipped presets: Krea 2 Turbo is a real graph, Ideogram 4.6 is still a placeholder."""

from pathlib import Path

import cli
import comfy_client as cc

HERE = Path(__file__).resolve().parent.parent


def shipped():
    return cc.load_config(HERE / "config.yaml")


def test_krea_is_the_default_and_has_no_placeholders():
    cfg = shipped()
    assert cfg.default_preset == "krea_2_turbo"
    wf = cc.load_workflow(cfg.presets["krea_2_turbo"], HERE)
    assert cc.placeholders_in(wf) == []
    assert cc.placeholders_in(cc.load_workflow(cfg.presets["custom"], HERE)), "the custom template is still a template"


def test_krea_node_ids_point_at_the_right_nodes():
    preset = shipped().presets["krea_2_turbo"]
    wf = cc.load_workflow(preset, HERE)
    kinds = {
        preset.base_image_node.node: "LoadImage",
        preset.mask_image_node.node: "LoadImageMask",
        preset.global_prompt_node.node: "CLIPTextEncode",
        preset.sampler_node: "KSampler",
        preset.output_node: "SaveImage",
    }
    for nid, kind in kinds.items():
        assert wf[nid]["class_type"] == kind, nid
    # Untouched pixels come from the original artboard: the last step composites onto the LoadImage.
    comp = wf[preset.output_node]["inputs"]["images"][0]
    assert wf[comp]["class_type"] == "ImageCompositeMasked"
    assert wf[comp]["inputs"]["destination"] == [preset.base_image_node.node, 0]
    assert wf[comp]["inputs"]["resize_source"] is True


def test_krea_patch_writes_images_prompt_and_sampler():
    preset = shipped().presets["krea_2_turbo"]
    wf = cc.patch_workflow(
        cc.load_workflow(preset, HERE), preset,
        base_image="vc_ab_1.png", mask_image="vc_mask_ab_1.png", regions_json="{}",
        combined_prompt="a potted plant", global_prompt="", seed=5,
    )
    assert wf["4"]["inputs"]["image"] == "vc_ab_1.png" and wf["5"]["inputs"]["image"] == "vc_mask_ab_1.png"
    assert wf["6"]["inputs"]["text"] == "a potted plant"
    assert wf["13"]["inputs"]["seed"] == 5 and wf["13"]["inputs"]["steps"] == 8 and wf["13"]["inputs"]["cfg"] == 1.0


def test_feather_defaults_to_the_preset():
    assert cli.parse_args([]).feather is None
    assert shipped().presets["krea_2_turbo"].mask_feather > 0
    assert cli.parse_args(["--feather", "0"]).feather == 0.0


def test_ideogram_preset_is_wired_to_its_graph():
    preset = shipped().presets["ideogram_4_6"]
    wf = cc.load_workflow(preset, HERE)
    assert cc.placeholders_in(wf) == []
    kinds = {
        preset.base_image_node.node: "LoadImage",
        preset.mask_image_node.node: "LoadImageMask",
        preset.global_prompt_node.node: "CLIPTextEncode",
        preset.sampler_node: "RandomNoise",
        preset.output_node: "SaveImage",
    }
    for nid, kind in kinds.items():
        assert wf[nid]["class_type"] == kind, nid
    comp = wf[preset.output_node]["inputs"]["images"][0]
    assert wf[comp]["class_type"] == "ImageCompositeMasked"
    assert wf[comp]["inputs"]["destination"] == [preset.base_image_node.node, 0]
    # The seed lands in RandomNoise's own input, not a stray `seed` key.
    patched = cc.patch_workflow(wf, preset, base_image="b.png", mask_image="m.png", regions_json="{}",
                                combined_prompt="x", global_prompt="", seed=9)
    assert patched[preset.sampler_node]["inputs"] == {"noise_seed": 9}
