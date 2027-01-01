"""只用合成图和本地离线目录。覆盖完整往返、保留字段、拒绝变体和独占写入。"""
import argparse
from copy import deepcopy
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import board_cpu_copy as tool
from board_finish import NOTIFY, RTX, UPSCALE, base, cli, graph


def fixture(work, args):
    """从公开测试图生成画布，再补入原件同款动态插座顺序和控件副本。"""
    api = graph("beta57", True, True, paired=True)
    api["8"]["inputs"]["vae_name"] = "Qwen\\" + base.VAE
    source, out = work / "api.json", work / "workflow.json"
    source.write_text(json.dumps(api), "utf8")
    cli(work, args, source, "--import-api", out, args.catalog.resolve(strict=True))
    doc = tool.decode(out.read_bytes())
    for n in doc["nodes"]:
        if n["type"] in (NOTIFY, base.SHOW):
            n["properties"]["ver"] = "1.2.5"
        elif n["type"] == base.GALLERY:
            n["properties"]["ver"] = "bd310af9b292da7a5b491c7b3c485d560a4857cf"
        elif n["type"] == RTX:
            ports = {p["name"]: p for p in n["inputs"]}
            n["inputs"] = [ports[name] for name, _ in tool.SLOTS]
            n["widgets_values_named"] = UPSCALE.copy()
            n["title"] = "对照节点"
            n["color"] = "#336699"
            n["properties"].update(cnr_id="comfyui_nvidia_rtx_nodes", ver="0.1.3",
                                   unrelated={"local": [1, 2, 3]}, ue_properties={
                                       "widget_ue_connectable": dict.fromkeys(UPSCALE, True),
                                       "version": "7.8", "input_ue_unconnectable": {}})
    doc["extra"] = {"linearData": {"inputs": [["fixture:6:width", "width"]], "outputs": ["15"]},
                    "ue_links": [], "links_added_by_ue": [], "keep": ["预览", {"id": 12}]}
    out.write_text(json.dumps(doc), "utf8")
    return out, doc


def expect_error(fn, kind=tool.Refused):
    try:
        fn()
    except kind:
        return
    raise AssertionError("应拒绝此输入")


def variants(doc):
    """每个变体只损坏一项，确保控件两份记录、端口和真实边表均受检查。"""
    changes = [
        (["type"], "ImageScaleBy"), (["mode"], 4), (["properties", "ver"], "0.1.4"),
        (["properties", "cnr_id"], "other"), (["widgets_values", 0], "target dimensions"),
        (["widgets_values", 1], 3), (["widgets_values_named", "quality"], "LOW"),
        (["widgets_values_named", "resize_type.scale"], 1.5),
        (["inputs", 2, "link"], 77), (["inputs", 3, "widget", "name"], "other"),
        (["inputs", 1, "type"], "COMBO"), (["inputs", 2, "extra"], "unrecognized"),
        (["outputs", 0, "links"], []), (["outputs", 0, "type"], "LATENT"),
        (["properties", "ue_properties", "widget_ue_connectable", "quality"], False),
        (["properties", "ue_properties", "input_ue_unconnectable"], {"images": True}),
    ]
    for path, value in changes:
        damaged = deepcopy(doc)
        current = next(n for n in damaged["nodes"] if n["type"] == RTX)
        for k in path[:-1]:
            current = current[k]
        current[path[-1]] = value
        yield damaged
    damaged = deepcopy(doc)
    damaged["extra"]["linearData"]["inputs"].append(["fixture:14:quality", "quality"])
    yield damaged
    damaged = deepcopy(doc)
    damaged["extra"]["links_added_by_ue"] = [123]
    yield damaged
    damaged = deepcopy(doc)
    damaged["links"].append([123, 9, 0, 14, 2, "IMAGE"])
    yield damaged
    damaged = deepcopy(doc)
    damaged["links"].append(damaged["links"][0])
    yield damaged
    damaged = deepcopy(doc)
    next(n for n in damaged["nodes"] if n["type"] == "SaveImage")["inputs"][0]["link"] = None
    yield damaged


def exercise(work, args):
    args.workflow, doc = fixture(work, args)
    original = args.workflow.read_bytes()
    initial = set(work.iterdir())
    args.write_copy = None
    tool.run(args)
    assert set(work.iterdir()) == initial
    args.write_copy = work / "copy.json"
    tool.run(args)
    saved = args.write_copy.read_bytes()
    after = json.loads(saved)
    previous = next(n for n in doc["nodes"] if n["type"] == RTX)
    current = next(n for n in after["nodes"] if n["type"] == tool.CORE)
    assert current["widgets_values"] == ["lanczos", 2.0]
    assert current["widgets_values_named"] == {"upscale_method": "lanczos", "scale_by": 2.0}
    assert current["inputs"][0]["link"] == previous["inputs"][0]["link"]
    assert current["outputs"][0]["links"] == previous["outputs"][0]["links"]
    assert current["properties"]["unrelated"] == previous["properties"]["unrelated"]
    for field in ("id", "order", "title", "color", "pos", "size", "mode", "flags"):
        assert current[field] == previous[field]
    after["nodes"][after["nodes"].index(current)] = previous
    assert after == doc
    expect_error(lambda: tool.run(args))
    assert args.write_copy.read_bytes() == saved
    args.write_copy = args.workflow
    expect_error(lambda: tool.run(args))
    # 模拟校验通过后同名文件被其他应用抢先创建。发布必须失败且保留对方的内容。
    args.write_copy = work / "collision.json"
    publish = os.link

    def race(staged, dest):
        dest.write_bytes(b"keep")
        publish(staged, dest)

    with patch.object(tool.os, "link", race):
        expect_error(lambda: tool.run(args), FileExistsError)
    assert args.write_copy.read_bytes() == b"keep"
    assert args.workflow.read_bytes() == original
    assert set(work.iterdir()) == initial | {work / "copy.json", work / "collision.json"}
    rejected = 0
    for damaged in variants(doc):
        expect_error(lambda: tool.replace(damaged))
        rejected += 1
    expect_error(lambda: tool.decode(b'{"nodes":[],"nodes":[]}'))
    info = tool.decode(args.catalog.read_bytes())
    info[tool.CORE]["input"]["required"]["scale_by"][1]["max"] = 1
    expect_error(lambda: tool.check_catalog(info))
    # 调换预览与保存的输入，边表和双向索引仍完全一致。须由完整分支校验拒绝。
    swapped = deepcopy(doc)
    nodes = {n["id"]: n for n in swapped["nodes"]}
    for edge in swapped["links"]:
        if edge[3] in (10, 15):
            edge[3] = 25 - edge[3]
            nodes[edge[3]]["inputs"][0]["link"] = edge[0]
    tool.validate_links(swapped)
    args.workflow = work / "swapped.json"
    args.workflow.write_text(json.dumps(swapped), "utf8")
    args.write_copy = work / "never.json"
    expect_error(lambda: tool.run(args), ValueError)
    assert not args.write_copy.exists()
    print(f"board_cpu_copy_test rejected={rejected} duplicate_keys=blocked preserved=match "
          "collision=blocked race=blocked swapped=blocked schema=blocked submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("需要启用 Python 断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--catalog", type=Path, required=True)
    parser.add_argument("--exe", type=Path, required=True)
    with TemporaryDirectory(prefix="board-cpu-test-") as folder:
        exercise(Path(folder), parser.parse_args())
