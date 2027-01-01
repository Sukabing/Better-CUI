"""隔离服务上的任务记录删除回归。只运行三张临时色卡，删除动作由 Rust 界面触发。"""
from io import BytesIO
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from urllib.parse import urlencode
from urllib.request import urlopen

from PIL import Image

from job_gallery import submit
from node_stars import ROOT, URL, check


def fetch(path):
    with urlopen(URL + path, timeout=10) as response:
        return json.load(response)


def verify_history(ids):
    """同时核对原始历史和任务列表，避免把筛选隐藏的记录误判为已删除。"""
    queue = fetch("/queue")
    assert not queue["queue_running"] and not queue["queue_pending"]
    jobs = fetch("/api/jobs")
    assert jobs["pagination"]["total"] == len(ids)
    assert {job["id"] for job in jobs["jobs"]} == set(ids)
    assert all(job["status"] == "completed" for job in jobs["jobs"])
    history = fetch("/history")
    assert set(history) == set(ids)
    return history


def read_png(desc, color):
    # 服务只负责临时预览。保存描述符后可在记录被移除时按原路径重新读取。
    assert desc["type"] == "temp" and desc["filename"].endswith(".png")
    assert not desc["subfolder"] and Path(desc["filename"]).name == desc["filename"]
    with urlopen(URL + "/view?" + urlencode(desc), timeout=10) as response:
        raw = response.read()
    with Image.open(BytesIO(raw)) as image:
        assert image.format == "PNG" and image.size == (64, 64)
        assert image.convert("RGB").tobytes() == color.to_bytes(3, "big") * (64 * 64)
    return raw


def exercise(user, account, env):
    # check() 已在这个端口启动独占服务并核对了随机账号。禁止传入自定义地址。
    assert URL == "http://127.0.0.1:18199"
    assert account in fetch("/users")["users"]
    verify_history([])
    colors = (0xFF0000, 0x00FF00, 0x0000FF)
    ids = []
    for color in colors:
        ids.append(submit({
            "1": {"class_type": "EmptyImage", "inputs": {
                "width": 64, "height": 64, "batch_size": 1, "color": color}},
            "2": {"class_type": "PreviewImage", "inputs": {"images": ["1", 0]}},
        }))
    assert len(set(ids)) == 3
    before = verify_history(ids)
    previews = []
    for job, color in zip(ids, colors):
        desc, = before[job]["outputs"]["2"]["images"]
        previews.append((desc, color, read_png(desc, color)))

    # ID 按创建顺序传给 Rust。多选第一、第三项后，中间一项必须完整保留。
    subprocess.run([
        "cargo", "test", "--release", "--locked", "--offline", "--features", "metrics",
        "history_remove_isolated", "--", "--ignored", "--nocapture", "--test-threads=1",
    ], cwd=ROOT, check=True, env={
        **env, "BETTER_CUI_REMOVE_IDS": ",".join(ids), "BETTER_CUI_REMOVE_BASE": URL,
    })
    remaining = verify_history([ids[1]])
    assert remaining[ids[1]] == before[ids[1]]
    for desc, color, data in previews:
        assert read_png(desc, color) == data
    print("history_remove submitted=3 removed=2 middle=unchanged png_bytes_unchanged=3 queue=empty")


if __name__ == "__main__":
    if len(sys.argv) != 1 or not __debug__:
        raise SystemExit("请使用普通 Python 解释器，无参数运行隔离测试。")
    with TemporaryDirectory(prefix="better-cui-history-remove-") as folder:
        check(Path(folder), exercise)
