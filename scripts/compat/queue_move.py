"""只在本次启动的回环 CPU 实例排队。测试素材均为合成文字，无需模型和用户目录。"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from http.client import HTTPConnection
import json
import math
import os
import re
from pathlib import Path
import shutil
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time

ROOT = Path(__file__).resolve().parents[2]
COMFY = ROOT / "target/comfy-test"
MOVE = "/better_cui/queue/move"
HEADER = {"Content-Type": "application/json", "X-Better-CUI-Queue": "1"}
MARKER = "BetterTestQueueMarker"


def require(ok, reason):
    if not ok:
        raise RuntimeError(reason)


class Local:
    """直接连接预留的回环端口，不读取环境代理，也不跟随重定向。"""

    def __init__(self, port):
        self.port = port

    def request(self, route, data=None, headers=None, expected=200):
        conn = HTTPConnection("127.0.0.1", self.port, timeout=12)
        body = data if isinstance(data, bytes) else None if data is None else json.dumps(data).encode()
        try:
            conn.request("GET" if body is None else "POST", route, body,
                         {"Content-Type": "application/json"} if headers is None else headers)
            reply = conn.getresponse()
            raw = reply.read()
            require(reply.status in (expected if isinstance(expected, tuple) else (expected,)),
                    f"{route} 状态码 {reply.status} 不符合预期")
            if route == MOVE and reply.status != 200:
                # 不在日志中输出服务响应。失败也必须仅返回固定错误代号。
                require(json.loads(raw) in [{"error": key} for key in
                         ("local_only", "json_required", "invalid_move", "queue_changed", "too_large")],
                        "拒绝响应包含非预期字段")
            return json.loads(raw)
        finally:
            conn.close()

    def snapshot(self):
        queue = self.request("/queue")
        # /queue 是堆数组，不能直接把原始行序当作执行顺序。
        return queue["queue_running"], sorted(queue["queue_pending"], key=lambda r: (r[0], r[1]))


@contextmanager
def isolated(folder, no_wmi):
    token = os.urandom(8).hex()
    fixture = "move_fixture_" + token
    extension = "better_cui_queue_" + token
    for module, source in [(fixture, Path(__file__).with_name("queue_fixture.py")),
                           (extension, ROOT / "integrations/better_cui_queue/__init__.py")]:
        directory = folder / "custom_nodes" / module
        directory.mkdir(parents=True)
        shutil.copyfile(source, directory / "__init__.py")
    (folder / "user").mkdir()
    with socket.socket() as guard:
        guard.bind(("127.0.0.1", 0))
        server = Local(guard.getsockname()[1])
    cmd = [sys._base_executable, "-B", "-s", "-X", "utf8"]
    if no_wmi:
        cmd += ["-c", "import os,runpy,sys;sys.modules['_wmi']=None;sys.argv.pop(0);"
                "sys.path[0]=os.path.dirname(sys.argv[0]);runpy.run_path(sys.argv[0],run_name='__main__')"]
    cmd += [str(COMFY / "main.py"), "--offline", "--cpu", "--cache-none",
            "--listen", "127.0.0.1", "--port", str(server.port),
            "--disable-all-custom-nodes", "--whitelist-custom-nodes", fixture, extension,
            "--disable-auto-launch", "--database-url", "sqlite:///:memory:",
            "--base-directory", str(folder), "--user-directory", str(folder / "user"),
            "--input-directory", str(folder / "input"), "--output-directory", str(folder / "output"),
            "--temp-directory", str(folder / "temp")]
    env = {**os.environ, "PYTHONPATH": str(ROOT / "target/test-venv/Lib/site-packages"),
           "CUDA_VISIBLE_DEVICES": "-1", "TEMP": str(folder), "TMP": str(folder),
           "HF_HOME": str(folder), "TORCH_HOME": str(folder), "PYTHONDONTWRITEBYTECODE": "1"}
    with (folder / "backend.log").open("xb") as log:
        proc = subprocess.Popen(cmd, env=env, cwd=folder, stdout=log, stderr=subprocess.STDOUT,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            deadline = time.monotonic() + 180
            while time.monotonic() < deadline:
                require(proc.poll() is None, "隔离服务提前退出")
                try:
                    nodes = server.request("/object_info")
                except OSError:
                    time.sleep(0.25)
                    continue
                # 在发送任何变更前确认端口归属。即便预留端口被抢也不能动既有队列。
                require(nodes.get(MARKER, {}).get("python_module") == "custom_nodes." + fixture
                        and "PreviewAny" in nodes, "隔离测试节点不匹配")
                stats = server.request("/system_stats")
                require([x["type"] for x in stats["devices"]] == ["cpu"], "需要 CPU 后端")
                require(server.snapshot() == ([], []) and not server.request("/history"),
                        "隔离服务不是空队列")
                print("CPU ComfyUI", stats["system"]["comfyui_version"], flush=True)
                yield server
                return
            raise TimeoutError("隔离服务启动超时")
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=30)


def verify(server):
    markers = {}

    def submit(label, delay=40, **options):
        graph = {"1": {"class_type": MARKER, "inputs": {"marker": label, "delay_ms": delay}},
                 "2": {"class_type": "PreviewAny", "inputs": {"source": ["1", 0]}}}
        result = server.request("/prompt", {"prompt": graph, **options})
        job = result["prompt_id"]
        markers[job] = label
        return job

    def order(ids):
        running, rows = server.snapshot()
        require(running == active and [r[1] for r in rows] == ids, "队列次序或运行项不符")
        live = server.request("/api/jobs?status=in_progress,pending")["jobs"]
        pending = sorted((r["priority"], r["id"]) for r in live if r["status"] == "pending")
        require(pending == [(r[0], r[1]) for r in rows], "任务摘要与堆不符")
        return {row[1]: row for row in rows}

    def move(ids, job, position):
        before = order(ids)
        args = {"pending": ids, "id": job, "position": position}
        result = server.request(MOVE, args, HEADER)
        require(result == {"moved": job, "position": position}, "移位回执字段不符")
        ids.remove(job)
        ids.insert(position - 1, job)
        after = order(ids)
        require(all(after[k] == before[k] for k in ids if k != job)
                and after[job][1:] == before[job][1:] and after[job][0] != before[job][0],
                "移位改变了其他任务或正文")

    gate = submit("gate", 6500)
    for _ in range(100):
        active, _ = server.snapshot()
        if active and active[0][1] == gate:
            break
        time.sleep(0.02)
    require(active and active[0][1] == gate, "等待节点未启动")
    ids = [submit(k) for k in ("a", "b", "c", "d")]
    initial = order(ids)
    valid = {"pending": ids, "id": ids[-1], "position": 1}
    bad = [
        (valid, {}, 403),
        (valid, {**HEADER, "Origin": f"http://127.0.0.1:{server.port}"}, 403),
        (valid, {**HEADER, "X-Forwarded-For": "192.0.2.1"}, 403),
        (valid, {**HEADER, "Host": "192.0.2.1"}, 403),
        (valid, {**HEADER, "Content-Type": "text/plain"}, 415),
        (b'{"id":"duplicate",' + json.dumps(valid).encode()[1:], HEADER, 400),
        (b'{invalid', HEADER, 400),
        (b' ' * (768 * 1024 + 1), HEADER, 413),
        ({**valid, "position": True}, HEADER, 400),
        ({**valid, "position": 0}, HEADER, 400),
        ({**valid, "position": len(ids) + 1}, HEADER, 400),
        ({**valid, "position": len(ids)}, HEADER, 400),
        ({**valid, "id": gate}, HEADER, 400),
        ({**valid, "pending": ids + ids[:1]}, HEADER, 400),
        ({**valid, "pending": ids + ["非法"]}, HEADER, 400),
        ({**valid, "pending": ids + ["x" * 129]}, HEADER, 400),
        ({**valid, "pending": ids + [f"e{i}" for i in range(4093)]}, HEADER, 400),
        ({**valid, "prompt": {}}, HEADER, 400),
        ({**valid, "pending": ids[1:]}, HEADER, 409),
        ({**valid, "pending": [ids[1], ids[0], *ids[2:]]}, HEADER, 409),
    ]
    for args, headers, status in bad:
        server.request(MOVE, args, headers, status)
    require(order(ids) == initial, "拒绝请求改变了队列")
    move(ids, ids[-1], 1)
    move(ids, ids[0], 3)
    move(ids, ids[0], len(ids))
    # 新提交的队首和普通任务须仍然分别在重排结果之前和之后。
    ids.insert(0, submit("front", front=True))
    ids.append(submit("tail"))
    order(ids)
    # 两个客户端提交同一个快照，只有一条可以生效。
    race = {"pending": ids, "id": ids[-1], "position": 2}
    with ThreadPoolExecutor(max_workers=2) as pool:
        replies = list(pool.map(lambda _: server.request(MOVE, race, HEADER, (200, 409)), range(2)))
    require({"moved": ids[-1], "position": 2} in replies and {"error": "queue_changed"} in replies,
            "并发移位没有拒绝过期请求")
    ids.insert(1, ids.pop())
    order(ids)
    # 同优先级按 ID 定序。不得借重写两个邻居的队号，为新目标强行腾出位置。
    equal = sorted(submit(k, number=0) for k in ("equal-1", "equal-2"))
    ids[2:2] = equal
    before = order(ids)
    server.request(MOVE, {"pending": ids, "id": ids[-1], "position": 4}, HEADER, 409)
    require(order(ids) == before, "相邻优先级冲突时改变了队列")
    # 数值不同也可能没有浮点中点。即使 ID 的字典序碰巧能夹在其中也不依赖它。
    ids[4:4] = [submit("near-1", number=1.0), submit("near-2", number=math.nextafter(1.0, 2.0))]
    before = order(ids)
    server.request(MOVE, {"pending": ids, "id": ids[-1], "position": 6}, HEADER, 409)
    require(order(ids) == before, "无浮点间隙时改变了队列")
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if server.snapshot() == ([], []):
            break
        time.sleep(0.1)
    history = server.request("/history")
    require(list(history) == [gate, *ids], "历史执行回执顺序错误")
    for job, entry in history.items():
        require(entry["status"]["status_str"] == "success"
                and entry["outputs"]["2"]["text"] == [markers[job]], "任务输出错误")
    print(f"queue_move moved=4 rejected={len(bad)+3} outputs={len(history)} running_unchanged=1 "
          "future_front=1 future_tail=1 race_winners=1", flush=True)


def run():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true")
    parser.add_argument("--test-exe", type=Path, help="另在同一空闲服务运行 Rust 界面测试")
    parser.add_argument("--probe-exe", type=Path, help="用 metrics 版验证隐藏任务窗口及 GPU 进程计数")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="queue-move-", dir=ROOT / "target") as tmp:
        with isolated(Path(tmp), args.no_wmi) as server:
            verify(server)
            if args.test_exe:
                require(server.snapshot() == ([], []), "后台仍有在途任务")
                before = set(server.request("/history"))
                case = "jobs::movement::tests::live_queue_move"
                env = {**os.environ, "BETTER_CUI_MOVE_ISOLATED": "1",
                       "BETTER_CUI_MOVE_SERVER": f"http://127.0.0.1:{server.port}"}
                result = subprocess.run([args.test_exe.resolve(strict=True), "--exact", case,
                                         "--ignored", "--nocapture", "--test-threads=1"],
                                        cwd=ROOT, capture_output=True, timeout=120, env=env)
                sys.stdout.buffer.write(result.stdout)
                sys.stderr.buffer.write(result.stderr)
                result.check_returncode()
                require(b"1 passed" in result.stdout, "未实际运行 Rust 队列测试")
                # Rust 测试会检查 UI 和每个 ID 的回执。再单独检查单工作线程完成的先后，
                # 排除只刷新了列表、实际仍按原顺序执行，或取消后重新提交的情况。
                history = server.request("/history")
                order = [row["outputs"]["2"]["text"][0] for key, row in history.items()
                         if key not in before and row["status"]["status_str"] == "success"]
                require(server.snapshot() == ([], []) and set(history) >= before
                        and len(history) == len(before) + 4
                        and order == ["move0", "move3", "move1", "move2"], "客户端实际执行顺序错误")
                print("queue_move_rust completed_order=1,4,2,3 new_jobs=4 idle=1")
            if args.probe_exe:
                # 仅向本次经过身份核对的临时服务提交三次内置四图示例。
                # 完成数、画布批次和历史缩略图由 Rust 校验，这里再核对真实历史与显存。
                require(server.snapshot() == ([], []), "隐藏窗口开始前队列不为空")
                before = set(server.request("/history"))
                result = subprocess.run([args.probe_exe.resolve(strict=True), "--queue-probe", "--hidden",
                                         "--server", f"http://127.0.0.1:{server.port}"],
                                        cwd=ROOT, timeout=120, capture_output=True)
                sys.stdout.buffer.write(result.stdout)
                sys.stderr.buffer.write(result.stderr)
                result.check_returncode()
                require(re.search(rb"queue_completed=3 latest_images=4 history_thumbnails=[1-9]\d*", result.stdout)
                        and re.search(rb"(?m)^samples=[1-9]\d* peak_local_bytes=0 peak_nonlocal_bytes=0\r?$",
                                      result.stdout), "窗口、缩略图或显存检查未通过")
                added = [entry for job, entry in server.request("/history").items() if job not in before]
                require(len(added) == 3 and all(entry["status"]["status_str"] == "success"
                        and len(entry["outputs"]["6"]["images"]) == 4 for entry in added)
                        and server.snapshot() == ([], []), "四图任务历史与窗口回执不一致")


if __name__ == "__main__":
    run()
