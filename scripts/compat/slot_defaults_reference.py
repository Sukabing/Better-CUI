"""从隔离 ComfyUI 提取松线建议注册表，对照 Rust 的两向候选顺序和数量上限。"""

import argparse
from importlib.metadata import version
import json
import os
from pathlib import Path
import subprocess
import tempfile

from playwright.sync_api import sync_playwright

from port_disconnect import backend, get

TEST = "app::middle_defaults::tests::browser_catalog_suggestions"
IMAGE = ["Reroute", "VAEEncode", "VAEEncodeForInpaint", "SaveImage", "PreviewImage"]
WIDTH = ["Reroute", "GetImageSize", "GetLatentSize", "TrainLoraNode", "GetAudioLatentSize"]


def read_tables(base):
    """在同一临时浏览器上下文切换建议数量，避免把截断的首屏误当成整表。"""
    tables = {}
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("Frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        page = browser.new_page()
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(base + "/")
                   and "/prompt" not in r.request.url else r.abort())
        page.goto(base + "/", wait_until="domcontentloaded")
        page.wait_for_function("""() => !!window.app?.canvas
            && !!window.LiteGraph?.registered_node_types?.EmptyImage
            && !!window.LiteGraph?.slot_types_default_out?.IMAGE""")
        for cap in (5, 1, 100):
            page.evaluate("""async cap => {
                await app.ui.settings.setSettingValue("Comfy.NodeSuggestions.number", cap)
            }""", cap)
            tables[cap] = page.evaluate("""() => ({
                out: LiteGraph.slot_types_default_out,
                in: LiteGraph.slot_types_default_in
            })""")
        browser.close()
    assert tables[5]["out"]["IMAGE"] == IMAGE and tables[5]["in"]["INT"] == WIDTH
    for side in ("out", "in"):
        full = tables[100][side]
        assert full and any(len(names) > 5 for names in full.values())
        for key, names in full.items():
            assert names[0] == "Reroute" and len(set(names)) == len(names) <= 100, (side, key)
        for cap in (1, 5):
            assert tables[cap][side] == {k: names[:cap] for k, names in full.items()}
    return tables


def verify(base, folder, tests):
    # Python 和 Rust 都保留 /object_info 的插入顺序，不能按类名重排后再作比较。
    catalog = get("/object_info", base)
    tables = read_tables(base)
    if tests:
        fixture = folder / "slot_defaults.json"
        fixture.write_text(json.dumps({"catalog": catalog, "tables": tables}), encoding="utf8")
        proc = subprocess.run([tests, "--ignored", "--exact", TEST, "--nocapture"],
                              env=dict(os.environ, BETTER_CUI_SLOT_DEFAULTS=str(fixture)),
                              cwd=folder, timeout=90, check=True, stdout=subprocess.PIPE)
        output = proc.stdout.decode("utf8", errors="replace")
        print(output, flush=True)
        # Rust 测试过滤不到任何项时仍会成功退出，逐项检查各方向的组数。
        assert "1 passed" in output
        for cap, table in tables.items():
            for side, groups in table.items():
                assert f"slot_defaults count={cap} side={side} groups={len(groups)}" in output
    assert not get("/history", base)
    queue = get("/queue", base)
    assert queue["queue_running"] == queue["queue_pending"] == []
    print(f"catalog={len(catalog)} out={len(tables[100]['out'])} in={len(tables[100]['in'])} "
          f"counts=1,5,100 rust={int(tests is not None)} submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-exe", type=Path, help="Rust 测试程序。省略时只检查原版注册表")
    parser.add_argument("--no-wmi", action="store_true", help="仅在隔离后端禁用 WMI 查询")
    args = parser.parse_args()
    binary = args.test_exe.resolve(strict=True) if args.test_exe else None
    with tempfile.TemporaryDirectory(prefix="better-slot-defaults-") as tmp:
        with backend(Path(tmp), args.no_wmi, port=18228) as base:
            verify(base, Path(tmp), binary)
