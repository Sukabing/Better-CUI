"""原版浏览器进度对照。仅运行本次隔离服务的合成文字节点，不读取用户资料或访问外网。"""
import argparse
from contextlib import contextmanager
from importlib.metadata import distributions
import json
import re
import os
from pathlib import Path
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright

from queue_move import COMFY, ROOT, Local, require


# 普通中间节点只有计算结果。动态展开出的子节点另带 UI 结果，强制后端发送
# 带原始动态 ID 和不同 display_node 的 executed，可以区分两种计数方式。
FIXTURE = '''
import time
from comfy.utils import ProgressBar
from comfy_execution.graph_utils import GraphBuilder
from comfy_execution.progress import get_progress_state
from comfy_execution.utils import get_executing_context


class RefSteps:
    @classmethod
    def INPUT_TYPES(cls):
        return {"required": {"marker": ("STRING", {"default": "one"})}}

    FUNCTION = "run"
    CATEGORY = "Better-CUI tests"
    RETURN_TYPES = ("STRING",)

    def run(self, marker):
        if marker == "state":
            # 只走进度注册表，不经 ProgressBar 的兼容回调。让原版至少有一帧
            # 可观察到 start_progress 的 0/1，再依次发送真实节点状态。
            node = get_executing_context().node_id
            time.sleep(.2)
            for step in range(4):
                get_progress_state().update_progress(node, step + 1, 4)
                time.sleep(.18)
            return (marker,)
        bar = ProgressBar(4)
        for step in range(4):
            bar.update_absolute(step + 1)
            time.sleep(.14)
        if marker == "child":
            return {"ui": {"text": [marker]}, "result": (marker,)}
        return (marker,)


class RefExpand:
    @classmethod
    def INPUT_TYPES(cls):
        return {"required": {}}

    FUNCTION = "run"
    CATEGORY = "Better-CUI tests"
    RETURN_TYPES = ("STRING",)

    def run(self):
        graph = GraphBuilder()
        child = graph.node("BetterRefSteps", marker="child")
        return {"expand": graph.finalize(), "result": (child.out(0),)}


NODE_CLASS_MAPPINGS = {"BetterRefSteps": RefSteps, "BetterRefExpand": RefExpand}
'''


@contextmanager
def isolated(folder, no_wmi, *, tiny=False):
    """独立空目录启用标准缓存。用随机插件名验证端口归属，避免连接已有后端。"""
    module = "progress_" + os.urandom(8).hex()
    plugin = folder / "custom_nodes" / module
    plugin.mkdir(parents=True)
    # 原生小模型探针固定访问 18190。只在成功预留这个端口且服务报告随机模块名时提交。
    fixture = Path(__file__).with_name("gpu_fixture.py").read_text("utf8") if tiny else FIXTURE
    expected = ("BCUI_TinyDiffusion", "BCUI_DeviceReport") if tiny else ("BetterRefSteps", "BetterRefExpand")
    (plugin / "__init__.py").write_text(fixture, encoding="utf8")
    (folder / "user").mkdir()
    with socket.socket() as guard:
        guard.bind(("127.0.0.1", 18190 if tiny else 0))
        server = Local(guard.getsockname()[1])
    cmd = [sys._base_executable, "-B", "-s", "-X", "utf8"]
    if no_wmi:
        cmd += ["-c", "import os,runpy,sys;sys.modules['_wmi']=None;sys.argv.pop(0);"
                "sys.path[0]=os.path.dirname(sys.argv[0]);runpy.run_path(sys.argv[0],run_name='__main__')"]
    cmd += [str(COMFY / "main.py"), "--offline", "--cpu", "--cache-classic",
            "--listen", "127.0.0.1", "--port", str(server.port),
            "--disable-all-custom-nodes", "--whitelist-custom-nodes", module,
            "--disable-auto-launch", "--database-url", "sqlite:///:memory:",
            "--base-directory", str(folder), "--user-directory", str(folder / "user"),
            "--input-directory", str(folder / "input"), "--output-directory", str(folder / "output"),
            "--temp-directory", str(folder / "temp")]
    if tiny:
        cmd += ["--preview-method", "latent2rgb", "--disable-dynamic-vram"]
    env = {**os.environ, "PYTHONPATH": str(ROOT / "target/test-venv/Lib/site-packages"),
           "CUDA_VISIBLE_DEVICES": "-1", "TEMP": str(folder), "TMP": str(folder),
           "HF_HOME": str(folder), "TORCH_HOME": str(folder), "PYTHONDONTWRITEBYTECODE": "1"}
    frontend = next(d.version for d in distributions(path=[env["PYTHONPATH"]])
                    if d.name.replace("-", "_").lower() == "comfyui_frontend_package")
    with (folder / "backend.log").open("xb") as log:
        proc = subprocess.Popen(cmd, env=env, cwd=folder, stdout=log, stderr=subprocess.STDOUT,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            deadline = time.monotonic() + 180
            while time.monotonic() < deadline:
                require(proc.poll() is None, "隔离 CPU 服务启动失败")
                try:
                    nodes = server.request("/object_info")
                except OSError:
                    time.sleep(.2)
                    continue
                require(all(nodes.get(k, {}).get("python_module") == "custom_nodes." + module
                            for k in expected), "隔离模块不匹配")
                stats = server.request("/system_stats")
                require([d["type"] for d in stats["devices"]] == ["cpu"], "需要 CPU 模式")
                require(server.snapshot() == ([], []) and not server.request("/history"), "队列非空")
                print("CPU ComfyUI", stats["system"]["comfyui_version"], "frontend", frontend, flush=True)
                yield server
                return
            raise TimeoutError("隔离服务启动超时")
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=30)


# 只监听原版 API 事件和 Pinia action，不替换 store 函数或注入模拟 WebSocket 事件。
# 动态节点内部 ID、输出文字和随机任务号都留在浏览器内，脚本只读取数字和布尔量。
ATTACH = """() => {
    const store = document.querySelector('[data-v-app]').__vue_app__.config.globalProperties
        .$pinia._s.get('execution');
    const jobs = new Map(), registered = [];
    function job(id){
        if(!jobs.has(id)) jobs.set(id, {trace:[], frames:[], nodes:[], cache:[], outputs:[],
            stateFrames:[],
            states:0, steps:0, redirected:0, resets:0, started:false, finished:false});
        return jobs.get(id);
    }
    function snap(j, kind) {
        const done = store.nodesExecuted, total = store.totalNodesToExecute;
        j.trace.push([kind,done,total,Math.round(store.executionProgress * 100)]);
    }
    store.$onAction(({name,args,after}) => {
        if (name !== "storeJob") return;
        const {id,nodes} = args[0];
        after(() => {
            registered.push(id);
            const j = job(id);
            j.nodes = nodes.map(String);
            j.queuedBehind = !!store.activeJobId && store.activeJobId !== id;
            if (store.activeJobId === id) snap(j,"registered");
        });
    },true);
    for(const kind of ["execution_start","execution_cached","executed","execution_success",
                       "progress_state","progress","execution_error","execution_interrupted"]) {
        app.api.addEventListener(kind, ev => {
            const d = ev.detail, id = d.prompt_id, j = job(id);
            if (kind === "execution_start") j.started = true;
            if (kind === "execution_cached") j.cache = d.nodes.map(String);
            if (kind === "executed") {
                j.outputs.push(String(d.node));
                if (d.display_node != null && String(d.node) !== String(d.display_node)) j.redirected++;
            }
            if (kind === "progress_state") {
                j.states++;
                // 仅状态用例独立于 progress 通道。保留页面实际收到的进度对象，
                // 这样能区分 0/1 起始值与根本未收到进度时的空状态。
                if(window.stateOnly && d.nodes["1"]?.state === "running") {
                    requestAnimationFrame(() => {
                        const raw = store._executingNodeProgress;
                        if(store.activeJobId === id && raw && String(raw.node)==="1")
                            j.stateFrames.push([raw.value,raw.max,
                                Math.round(store.executingNodeProgress * 100),
                                Math.round(store.executionProgress * 100)]);
                    });
                }
            }
            if (kind === "progress") {
                j.steps++;
                // 原版按动画帧合并进度。等它更新后再读取实际节点进度。
                requestAnimationFrame(() => {
                    if(store.activeJobId === id) j.frames.push([d.value,d.max,
                        Math.round((store.executingNodeProgress ?? 0) * 100),
                        Math.round(store.executionProgress * 100)]);
                });
            }
            if(kind === "execution_success") {
                j.finished = true;
                if(!store.activeJobId && !store.totalNodesToExecute &&
                   !store.nodesExecuted && !store.executionProgress) j.resets++;
            }
            if(kind.startsWith("execution_") || kind === "executed") snap(j,kind);
        });
    }
    window.progressCount = () => registered.filter(id => job(id).finished).length;
    window.progressSummary = () => registered.map(id => {
        const j=job(id);
        return {size:j.nodes.length, cache:j.cache.length, outputs:j.outputs.length, states:j.states,
            steps:j.steps, redirected:j.redirected, dynamic:j.outputs.filter(x=>!j.nodes.includes(x)).length,
            cachedOutput:j.outputs.filter(x=>j.cache.includes(x)).length, queuedBehind:j.queuedBehind,
            trace:j.trace, frames:j.frames, resets:j.resets, stateFrames:j.stateFrames};
    });
    // 通过真实图对象与 queuePrompt 构建并排队，不直接向服务手写执行图。
    function pair(kind, marker) {
        const src=LiteGraph.createNode(kind), dst=LiteGraph.createNode("PreviewAny");
        app.graph.add(src); app.graph.add(dst);
        if(marker) src.widgets.find(w=>w.name==="marker").value=marker;
        src.connect(0,dst,0);
        return {src,dst};
    }
    app.graph.clear();
    const a=pair("BetterRefSteps","one");
    pair("BetterRefSteps","two");
    window.submitPartial=async()=>{
        a.src.widgets.find(w=>w.name==="marker").value="changed";
        await app.queuePrompt(0,1,[String(a.dst.id)]);
    };
    window.submitState=async()=>{
        app.graph.clear();
        pair("BetterRefSteps","state");
        window.stateOnly=true;
        await app.queuePrompt(0,1);
    };
    window.submitExpansion=async()=>{
        app.graph.clear();
        pair("BetterRefExpand");
        await app.queuePrompt(0,1);
    };
}"""


def probe(server):
    base = f"http://127.0.0.1:{server.port}"
    requests = []
    rejected = []

    def allow(route):
        req = route.request
        if not req.url.startswith(base + "/"):
            return route.abort()
        if req.method == "POST" and urlsplit(req.url).path in ("/prompt", "/api/prompt"):
            body = req.post_data_json
            graph = body["prompt"]
            # 只放行五次预期的原版提交。图标题等可变元数据与输入无关，保留原样。
            index = len(requests)
            actual = {k: (v["class_type"], v["inputs"]) for k, v in graph.items()}
            wanted = {"1": ("BetterRefExpand", {}), "2": ("PreviewAny", {"source": ["1", 0]})}
            if index < 3:
                wanted.update({
                    "1": ("BetterRefSteps", {"marker": "changed" if index == 2 else "one"}),
                    "3": ("BetterRefSteps", {"marker": "two"}),
                    "4": ("PreviewAny", {"source": ["3", 0]}),
                })
            if index == 4:
                wanted["1"] = ("BetterRefSteps", {"marker": "state"})
            targets = body.get("partial_execution_targets", [])
            if index >= 5 or actual != wanted or targets != (["2"] if index == 2 else []):
                # 只记录计数，若前端启动时默认图覆盖了合成图，立即指出失败阶段。
                rejected.append((index, len(graph), len(targets)))
                return route.abort()
            requests.append((len(graph), len(targets)))
        return route.continue_()

    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                    args=["--disable-gpu", "--disable-background-networking",
                                          "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1"])
        context = browser.new_context(service_workers="block")
        context.route("**/*", allow)
        context.route_web_socket(re.compile(rf"^wss?://(?!127\.0\.0\.1:{server.port}/)"),
                                 lambda ws: ws.close())
        page = context.new_page()
        page.set_default_timeout(25000)
        page.goto(base + "/", wait_until="domcontentloaded")
        # 节点注册完成后 GraphCanvas 仍可能在恢复初始工作流。等工作区启动结束、
        # 活动文档就绪再清空画布，避免异步载入覆盖测试节点。
        page.wait_for_function("""() => window.app?.graph && window.app?.queuePrompt &&
            window.LiteGraph?.registered_node_types?.BetterRefSteps && app.api?.socket?.readyState===1 &&
            app.extensionManager?.spinner === false && !!app.extensionManager.workflow?.activeWorkflow""")
        page.evaluate(ATTACH)
        for count, script in [(2, "()=>app.queuePrompt(0,2)"), (3, "()=>submitPartial()"),
                              (4, "()=>submitExpansion()"), (5, "()=>submitState()")]:
            page.evaluate(script)
            require(not rejected and len(requests) == count,
                    f"原版请求与合成图不一致 expected={count} allowed={len(requests)} rejected={rejected}")
            try:
                page.wait_for_function("n=>progressCount()===n", arg=count)
            except Exception:
                print("incomplete_stage", count, "completed", page.evaluate("()=>progressCount()"),
                      "registered", page.evaluate("()=>progressSummary().length"),
                      "history", len(server.request("/history")), flush=True)
                raise
        summary = page.evaluate("()=>progressSummary()")
        browser.close()
    require(requests == [(4, 0), (4, 0), (4, 1), (2, 0), (2, 0)], "提交次数或局部目标数量错误")
    history = server.request("/history")
    require(len(summary) == len(history) == 5 and server.snapshot() == ([], []), "执行未完成")
    require(summary[1]["queuedBehind"], "第二份任务未在首份执行期间入队")
    # registered 是 HTTP 回执处理点，可能排在 execution_cached 之前或之后。
    # 允许缓存先到导致短暂的 2/2。完整注册之后，局部执行仍应以四个节点为分母。
    cases = [
        ("full", 4, 0, 16, 8, [[1, 4, 25], [2, 4, 50]], {0, 25}),
        ("cached", 4, 4, 2, 0, [[4, 4, 100], [4, 4, 100]], set()),
        ("partial", 4, 2, 8, 4, [[3, 4, 75]], {50}),
        ("expanded", 2, 0, 10, 4, [[1, 3, 33], [2, 3, 67]], {0}),
        ("state_only", 2, 0, 8, 0, [[1, 2, 50]], set()),
    ]
    for (case, size, cache, states, steps, hits, overall), job, entry in zip(
            cases, summary, history.values(), strict=True):
        require(entry["status"]["status_str"] == "success" and len(entry["outputs"]) == len(hits),
                case + " 真实执行结果错误")
        trace = job["trace"]
        require([e[0] for e in trace if e[0] != "registered"] ==
                ["execution_start", "execution_cached", *(["executed"] * len(hits)), "execution_success"],
                case + " 事件顺序错误")
        require([e[1:] for e in trace if e[0] == "executed"] == hits, case + " 原版进度不一致")
        require(job["resets"] == 1 and trace[-1][1:] == [0, 0, 0], case + " 完成后未复位")
        require((job["size"], job["cache"], job["states"], job["steps"]) ==
                (size, cache, states, steps), case + " 步数、状态或缓存不符")
        require(job["dynamic"] == job["redirected"] == int(case == "expanded")
                and job["cachedOutput"] == (2 if case == "cached" else 0), case + " 执行 ID 不符")
        # RAF 允许合并多步。只断言在真实帧里读到两种独立的进度，精确消息数由上面核对。
        pairs = {(node, total) for _, _, node, total in job["frames"] if node in (25, 50, 75, 100)}
        require(overall <= {total for _, total in pairs}, case + " 未采到对应的节点进度")
        print(case, json.dumps(job, separators=(",", ":")), flush=True)
        if case == "state_only":
            require(job["stateFrames"] == [[0, 1, 0, 0], [1, 4, 25, 0], [2, 4, 50, 0],
                                          [3, 4, 75, 0], [4, 4, 100, 0]], "仅状态进度采样错误")
    print("progress_reference jobs=5 measured=pinia submitted_from=browser queue_idle=1")


def rust(server, exe):
    name = "backend::overall::tests::live_progress"
    env = {**os.environ, "BCUI_PROGRESS_URL": f"http://127.0.0.1:{server.port}"}
    result = subprocess.run([exe.resolve(strict=True), "--ignored", "--exact", name, "--nocapture",
                             "--test-threads=1"], cwd=ROOT, capture_output=True, timeout=120, env=env)
    sys.stdout.buffer.write(result.stdout)
    sys.stderr.buffer.write(result.stderr)
    result.check_returncode()
    require(b"1 passed" in result.stdout, "测试程序没有实际运行进度用例")
    history = server.request("/history")
    require(server.snapshot() == ([], []) and len(history) == 5
            and all(e["status"]["status_str"] == "success" for e in history.values())
            and [len(e["outputs"]) for e in history.values()] == [2, 2, 1, 2, 1],
            "Rust 的执行回执与原版不符")
    print("progress_reference_rust jobs=5 outputs=2,2,1,2,1 queue_idle=1")


def run():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true")
    parser.add_argument("--test-exe", type=Path, help="在新的空缓存实例追加运行 Rust 测试")
    args = parser.parse_args()
    with TemporaryDirectory(dir=ROOT / "target", prefix="progress-reference-") as tmp:
        with isolated(Path(tmp), args.no_wmi) as server:
            probe(server)
    # ComfyUI 任务历史与执行缓存独立。清空历史并不能保证 Rust 的首个执行是冷启动。
    if args.test_exe:
        with TemporaryDirectory(dir=ROOT / "target", prefix="progress-rust-") as tmp:
            with isolated(Path(tmp), args.no_wmi) as server:
                rust(server, args.test_exe)


if __name__ == "__main__":
    run()
