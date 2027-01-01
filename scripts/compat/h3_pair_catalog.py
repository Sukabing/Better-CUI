"""临时加载配对 Director，从真实 /object_info 读取两个声明，合入独立离线目录。"""
import argparse
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.request import build_opener, ProxyHandler

from pair_director import install, ROOT


def capture(folder, *, installer=install, classes=("ComfyMiniMaxH3Director", "H3ConcatManifest"),
            exercise=None):
    """每次只加载指定的配对包，给导演和图库安装器共用同一套回环检查。"""
    prefix = "paired_gallery_" if classes == ("DanbooruGalleryNode",) else "paired_h3_"
    module = prefix + os.urandom(8).hex()
    plugins = folder / "custom_nodes"
    plugins.mkdir()
    installer(plugins / module)
    (folder / "user").mkdir()
    cmd = [sys._base_executable, "-B", "-s", "-X", "utf8", str(ROOT / "comfy-test/main.py"),
           "--cpu", "--listen", "127.0.0.1", "--port", "18229", "--disable-auto-launch",
           "--disable-all-custom-nodes", "--whitelist-custom-nodes", module,
           "--base-directory", str(folder), "--user-directory", str(folder / "user"),
           "--database-url", "sqlite:///:memory:"]
    env = dict(os.environ, PYTHONPATH=str(ROOT / "test-venv/Lib/site-packages"),
               TEMP=str(folder), TMP=str(folder), CUDA_VISIBLE_DEVICES="-1")
    client = build_opener(ProxyHandler({}))
    with socket.socket() as guard:
        guard.bind(("127.0.0.1", 18229))
    log = folder / "backend.log"
    with log.open("wb") as stream:
        process = subprocess.Popen(cmd, env=env, cwd=folder, stdout=stream, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 150
            while process.poll() is None and time.monotonic() < deadline:
                try:
                    with client.open("http://127.0.0.1:18229/object_info", timeout=15) as r:
                        info = json.load(r)
                except OSError:
                    time.sleep(.5)
                    continue
                if not all(k in info for k in classes):
                    raise RuntimeError(log.read_text("utf8", errors="replace")[-2400:])
                pair = {k: info[k] for k in classes}
                for node in pair.values():
                    if node["python_module"] != "custom_nodes." + module:
                        raise RuntimeError("节点来自其他插件")
                # 确认目录来自本轮随机插件后，才允许可选的内置样本测试。
                if exercise is not None:
                    exercise(client)
                return pair
            raise RuntimeError(log.read_text("utf8", errors="replace")[-1200:])
        finally:
            if process.poll() is None:
                process.terminate()
            process.wait(timeout=30)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("catalog", type=Path)
    parser.add_argument("dest", type=Path)
    args = parser.parse_args()
    catalog = json.loads(args.catalog.read_bytes())
    with TemporaryDirectory(prefix="h3-pair-") as work:
        pair = capture(Path(work))
    # 按真实节点声明替换，不给旧节点添加未经验证的能力标记。
    for key, value in pair.items():
        if any(catalog[key][k] != value[k] for k in ("output", "output_node")):
            raise ValueError(f"{key} 输出协议不符")
    if pair["H3ConcatManifest"]["input"]["required"]["delete_sources"][1].get("better_cui_director") != 1:
        raise ValueError("服务端没有注册同一份配对导演与拼接节点")
    catalog.update(pair)
    with args.dest.open("x", encoding="utf8") as stream:
        json.dump(catalog, stream, ensure_ascii=False, separators=(",", ":"))
    print(f"paired declarations={len(pair)} catalog={len(catalog)} submitted=0")
