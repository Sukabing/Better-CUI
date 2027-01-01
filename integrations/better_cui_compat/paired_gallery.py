"""仅供显式配对的图库服务。保留原节点的图像/提示词列表端口和固定选择处理。

候选解析、站点筛选及抽样共用 Better-CUI 的 Rust 实现。工作流不提供可执行路径、
主机、端口或 CLI 参数。加载插件、读取目录及计算缓存签名均不检索帖子。
"""
import json
from pathlib import Path
import subprocess
import time

_LIMIT = 8 << 20
_DEFAULTS = dict(selection_data="{}", filter_data="{}", search_query="", search_rating="general",
                 search_categories="[]", source="danbooru")


def _draw(executable, port, payload):
    """使用管道避免搜索条件出现在进程命令行，中断或超时后回收本次子进程。"""
    import nodes
    raw = json.dumps(payload, ensure_ascii=False, allow_nan=False).encode("utf8")
    if len(raw) > _LIMIT:
        raise ValueError("图库抽取参数过大")
    deadline = time.monotonic() + 150
    nodes.before_node_execution()
    with subprocess.Popen([executable, "--gallery-draw", str(port)], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0)) as child:
        try:
            while True:
                try:
                    data, error = child.communicate(input=raw, timeout=.15)
                    break
                except subprocess.TimeoutExpired:
                    raw = None  # communicate 重试必须沿用已写入的请求
                    nodes.before_node_execution()
                    if time.monotonic() >= deadline:
                        raise TimeoutError("图库抽取超时")
        finally:
            if child.poll() is None:
                child.kill()
                child.communicate()
        nodes.before_node_execution()
        if child.returncode or len(data) > _LIMIT:
            # 不把含本机路径或插件日志的整段 stderr 放进公开的历史记录。
            if b"Error: " in error and "候选不足".encode() in error:
                raise ValueError("图库候选不足，请调整条件或抽取数量")
            raise ValueError("图库抽取失败，请核对搜索条件、本机端口和配对程序")
        items = json.loads(data)["selections"]
        if not isinstance(items, list) or len(items) != payload["random_count"]:
            raise ValueError("图库抽取结果数不符")
        return data.decode("utf8"), items


def _load_ordered(load, items, kwargs):
    """仅用于随机模式的多张原图。保留固定版解码和失败占位，在图片之间响应中断。"""
    import nodes
    images, prompts = [], []
    for item in items:
        raw = json.dumps({"selections": [item]}, ensure_ascii=False, allow_nan=False)
        # 上游会捕获单张加载异常并填入占位图。检查必须放在该调用之外，
        # 否则会把中断也转成占位图，并继续读取后续 URL。
        nodes.before_node_execution()
        batch, text = load(selection_data=raw, **kwargs)
        if len(batch) != 1 or len(text) != 1:
            raise ValueError("图库图片与提示词数量不符")
        images.append(batch[0])
        prompts.append(text[0])
    # 最后一张在途时也可能发生取消，不能把部分结果送往下游。
    nodes.before_node_execution()
    return images, prompts


def pair(gallery, executable, *, allow_search=True):
    """安装器锁定本机程序位置。原版固定列表不经过抽取子进程。"""
    program = str(Path(executable).resolve(strict=True))

    class PairedGallery(gallery):
        FUNCTION = "execute_paired"

        @classmethod
        def INPUT_TYPES(cls):
            fields = gallery.INPUT_TYPES()
            fields["required"] = {
                "random_mode": ("BOOLEAN", {"default": False, "better_cui_draw": 1,
                                            "better_cui_site": allow_search}),
                "random_count": ("INT", {"default": 1, "min": 1, "max": 40}),
                "seed": ("INT", {"default": 0, "min": 0, "max": 2**64 - 1,
                                 "control_after_generate": True}),
            }
            fields["hidden"] = {
                key: ("STRING", {"default": value, "forceInput": True})
                for key, value in _DEFAULTS.items()
            }
            fields["hidden"].update(execution_graph="DYNPROMPT", unique_id="UNIQUE_ID")
            return fields

        @classmethod
        def IS_CHANGED(cls, random_mode=False, **kwargs):
            # 相同种子的下一次运行仍可能有新的帖子或黑名单，连线也可能切换到图像输出。
            if random_mode:
                return float("nan")
            return super().IS_CHANGED(**kwargs)

        def execute_paired(self, random_mode, random_count, seed, execution_graph, unique_id, **kwargs):
            if random_mode is False:
                return super().get_selected_data(**kwargs)
            if (random_mode is not True or type(random_count) is not int or not 1 <= random_count <= 40
                    or type(seed) is not int or not 0 <= seed < 2**64):
                raise ValueError("图库开关、数量或种子无效")
            if execution_graph is None or not unique_id:
                raise ValueError("随机图库缺少执行图")
            # 从本次实际图读取下游。仅连接提示词或单独执行图库时，不触发图片下载。
            has_image = any(isinstance(v, list) and v == [unique_id, 0]
                            for key in execution_graph.all_node_ids()
                            for v in execution_graph.get_node(key)["inputs"].values())
            payload = {key: kwargs.pop(key, default) for key, default in _DEFAULTS.items()}
            payload.update(seed=seed, random_count=random_count, prompts_only=not has_image)
            from server import PromptServer
            port = PromptServer.instance.port if allow_search else 0
            selected, items = _draw(program, port, payload)
            if has_image and len(items) > 1:
                return _load_ordered(super().get_selected_data, items, kwargs)
            return super().get_selected_data(selection_data=selected, **kwargs)

    return PairedGallery
