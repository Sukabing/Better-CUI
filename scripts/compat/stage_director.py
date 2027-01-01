"""固定版本的 Director 编辑器对照。只安装到测试后端，不安装模型或媒体上传路由。
INPUT_TYPES、输出端口、时长与区间取上游原函数，提交 Director 做推理会立即失败。
"""
import ast
import hashlib
import io
from pathlib import Path
from urllib.request import urlopen
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[2] / "target"
DEST = ROOT / "comfy-test/custom_nodes/better_director_fixture"
REV = "19b6a7325b1abdd8706b3c2f7d8ecf70a1126181"
SHA = "120c0a74b0cb0567427a9880d975bbeb2d5fb27044e488c73265ff2983929106"


def checked_zip():
    archive = ROOT / "director.zip"
    if archive.exists():
        data = archive.read_bytes()
    else:
        url = f"https://codeload.github.com/AIMixer/ComfyUI_MiniMaxH3_Director/zip/{REV}"
        with urlopen(url, timeout=40) as r:
            data = r.read(4 << 20)
    if hashlib.sha256(data).hexdigest() != SHA:
        raise ValueError("Unexpected Director source")
    return ZipFile(io.BytesIO(data))


def sources():
    with checked_zip() as z:
        return {p.split("/", 1)[1]: z.read(p).decode("utf8") for p in z.namelist()
                if p.endswith((".py", ".js"))}


def pick(src, names):
    """仅保留指定的顶层声明。缺少任一函数时停止，避免静默换用简化公式。"""
    parts = []
    for n in ast.parse(src).body:
        if getattr(n, "name", "") in names:
            parts.append(ast.unparse(n))
    if len(parts) != len(names):
        raise ValueError(names)
    return "\n".join(parts) + "\n"


def build():
    src = sources()
    common = src["nodes/director_common.py"]
    director = src["nodes/director.py"]
    gen = src["director/gen_timeline.py"]
    code = src["lib/task_prompts.py"] + "\nimport comfy.samplers\n"
    code += pick(common, ["timeline_required_inputs", "director_perf_inputs"])
    code += director[director.index("_CATEGORY ="):director.index("    @classmethod\n    def VALIDATE_INPUTS")]
    code += director[director.index("    RETURN_TYPES ="):director.index("    def execute(")]
    code += '''
    def execute(self, **kwargs):
        raise RuntimeError("UI-only fixture, no diffusion model")

WEB_DIRECTORY = "./js"
NODE_CLASS_MAPPINGS = {"ComfyMiniMaxH3Director": MiniMaxH3Director}
'''
    code += pick(src["director/fl2v_timeline.py"], ["_duration_to_minimax_frames"])
    code += gen[gen.index("VIDEO_BATCH_KEYS ="):gen.index("def is_gen_task_key")]
    code += pick(gen, ["is_video_batch_task_key", "_min_frames_for_task",
                       "_segment_frame_count", "_gen_segment_ranges"]).replace(
        "from .fl2v_timeline import _duration_to_minimax_frames", "pass")
    compile(code, "director", "exec")
    # 直接运行原版节点及时间线 JS。媒体和外部请求由对照页的网络规则隔离。
    js = {p.split("/")[-1]: body for p, body in src.items() if p.startswith("web/js/") and p.endswith(".js")}
    return {"__init__.py": code, **{"js/" + k: v for k, v in js.items()}}


if __name__ == "__main__":
    if DEST.resolve() != DEST or not DEST.parent.is_dir():
        raise ValueError(DEST)
    for name, body in build().items():
        path = DEST / name
        if path.resolve() != path:
            raise ValueError(path)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(body, encoding="utf8")
