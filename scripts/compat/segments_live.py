"""从隔离 ComfyUI 的历史生成独立拼接工作流，再核对 CPU 预览及最终音视频。
需要 node_stars.py 的 Windows 环境。只向临时用户提交已校验的单节点图。
"""
import argparse
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import time
from urllib.request import build_opener, ProxyHandler, Request

from h3_manifest_test import clip, verify_join
from node_stars import URL, check


def run(exe, tests):
    with TemporaryDirectory(prefix="better-join-") as tmp:
        root = Path(tmp)
        fixtures = root / "output" / "source"
        fixtures.mkdir(parents=True)
        clip(fixtures / "red.mp4", "red", 440)
        clip(fixtures / "blue.mp4", "blue", 880)

        def exercise(_user, account, env):
            client = build_opener(ProxyHandler({}))

            def api(route, payload=None):
                body = None if payload is None else json.dumps(payload).encode()
                req = Request(URL + route, data=body,
                              headers={"Comfy-User": account, "Content-Type": "application/json"})
                with client.open(req, timeout=30) as response:
                    return json.load(response)

            # 同一版目录同时用于 CLI 和在线窗口。验证拒绝覆盖后才开始排队。
            catalog = root / "catalog.json"
            catalog.write_text(json.dumps(api("/object_info")), "utf8")
            copy = root / "copy.json"
            args = [exe, "--join-clips", "--catalog", catalog, "--write-copy", copy]
            for bad in ["../a.mp4", "https://invalid/a.mp4", "/private/a.mp4"]:
                assert subprocess.run([*args, bad], capture_output=True).returncode and not copy.exists()
            paths = ["clips/z-red.mp4", "clips/a-blue.mp4"]
            subprocess.run([*args, *paths], check=True)
            content = copy.read_bytes()
            assert subprocess.run([*args, "other.mp4"], capture_output=True).returncode
            assert copy.read_bytes() == content and api("/history") == {}
            export = root / "api.json"
            subprocess.run([exe, copy, "--catalog", catalog, "--export-api", export], check=True)
            graph = json.loads(export.read_bytes())
            assert list(graph) == ["1"] and graph["1"]["class_type"] == "H3ConcatManifest"
            values = graph["1"]["inputs"]
            assert json.loads(values["manifest_json"]) == {"segments": paths}
            assert values["delete_sources"] is False and values["verify"] is True
            assert values["skip_signature_check"] is False and "after" not in values

            # 先生成红片再生成蓝片。界面按最新在前，选择顺序和字母顺序相反。
            for color, name in zip(("red", "blue"), paths):
                inputs = {**values, "filename": Path(name).name, "output_dir": "clips",
                          "manifest_json": json.dumps({"segments": [f"source/{color}.mp4"]})}
                job = api("/prompt", {"prompt": {"1": {"class_type": "H3ConcatManifest",
                                                       "inputs": inputs}}})["prompt_id"]
                deadline = time.monotonic() + 40
                while time.monotonic() < deadline:
                    entry = api("/history/" + job).get(job)
                    if entry:
                        assert entry["status"]["completed"] and entry["status"]["status_str"] == "success"
                        break
                    time.sleep(.1)
                else:
                    raise TimeoutError("隔离服务未返回色卡")
            originals = [(root / "output" / name).read_bytes() for name in paths]
            subprocess.run([tests, "--ignored", "--exact", "app::segments::tests::segments_history_live",
                            "--nocapture"], env={**env, "BETTER_CUI_JOIN_ACCOUNT": account}, check=True, timeout=150)
            history = list(api("/history").values())
            assert len(history) == 3 and history[-1]["status"]["status_str"] == "success"
            # 点击历史后导出的执行参数必须与 CLI 指定相同路径时一致。
            sent = history[-1]["prompt"][2]
            assert list(sent) == ["1"] and sent["1"]["inputs"] == values
            joined, = (root / "output" / "joined").glob("*.mp4")
            verify_join(joined)
            assert originals == [(root / "output" / name).read_bytes() for name in paths]
            print("segments history=2 new_tasks=1 api=match order=red-blue frames=16 audio=present sources=unchanged")

        check(root, exercise, compat=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--tests", type=Path, required=True)
    options = parser.parse_args()
    run(options.exe.resolve(strict=True), options.tests.resolve(strict=True))
