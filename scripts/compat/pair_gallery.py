"""为 Better-CUI 装配独立图库后端。只取固定版图库及其依赖，不加载其他节点或元数据钩子。"""
import argparse
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import time
from urllib.request import Request, urlopen
from zipfile import ZipFile

from stage_board import REV, ROOT, SHA


def files(archive):
    if archive is None:
        url = f"https://codeload.github.com/Aaalice233/ComfyUI-Danbooru-Gallery/zip/{REV}"
        with urlopen(url, timeout=60) as response:
            data = response.read(16 << 20)
    else:
        data = archive.read_bytes()
    if sha256(data).hexdigest() != SHA:
        raise ValueError("图库压缩包版本或摘要不符")
    with ZipFile(BytesIO(data)) as z:
        prefix = z.namelist()[0]
        for item in z.infolist():
            name = item.filename.removeprefix(prefix)
            # 跳过上游 py/__init__.py 自动加载的无关钩子。在线联想使用上游的无数据库路径。
            if (name in ("LICENSE", "config.json", "requirements.txt", "py/utils/logger.py")
                    or (name.startswith("py/danbooru_gallery/") and name.endswith((".py", ".csv", ".json")))):
                yield name, z.read(item)


def install(dest, exe, archive, allow_search):
    dest = dest.absolute()
    program = exe.resolve(strict=True)
    if not program.is_file() or dest.exists() or not dest.parent.is_dir() or dest.resolve() != dest:
        raise ValueError("请指定可执行程序和已有父目录中的新目录")
    sources = dict(files(archive))
    sources["py/__init__.py"] = sources["py/utils/__init__.py"] = b""
    sources["paired_gallery.py"] = (ROOT.parent / "integrations/better_cui_compat/paired_gallery.py").read_bytes()
    sources["LICENSE.Better-CUI"] = (ROOT.parent / "LICENSE").read_bytes()
    sources["__init__.py"] = f'''"""Better-CUI 配对入口。原图库为 MIT，配对代码许可见 LICENSE.Better-CUI。"""
from .py.danbooru_gallery import NODE_CLASS_MAPPINGS as original
from .py.danbooru_gallery import NODE_DISPLAY_NAME_MAPPINGS
from .paired_gallery import pair

NODE_CLASS_MAPPINGS = {{"DanbooruGalleryNode": pair(
    original["DanbooruGalleryNode"], {str(program)!r}, allow_search={allow_search!r}
)}}
'''.encode("utf8")
    dest.mkdir()
    for name, data in sources.items():
        path = dest / name
        if not path.resolve().is_relative_to(dest):
            raise ValueError("图库压缩包路径无效")
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("xb") as stream:
            stream.write(data)


def exercise_list(client):
    """验证真正生成的插件能启动 Rust 子进程。不提交外部地址、空候选或用户数据。"""
    def api(path, payload=None):
        req = Request("http://127.0.0.1:18229/" + path,
                      data=None if payload is None else json.dumps(payload).encode(),
                      headers={"Content-Type": "application/json"})
        with client.open(req, timeout=15) as response:
            return json.load(response)

    options = dict(random_mode=True, random_count=2, seed=42, filter_data="{}", search_query="",
                   search_rating="general", search_categories="[]", source="danbooru",
                   selection_data=json.dumps({"selections": [{"prompt": "A"}, {"prompt": "B"}]}),
                   danbooru_gallery_widget="")
    graph = {"1": {"class_type": "DanbooruGalleryNode", "inputs": options},
             "2": {"class_type": "PreviewAny", "inputs": {"source": ["1", 1]}}}
    pid = api("prompt", {"prompt": graph})["prompt_id"]
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        entry = api("history/" + pid).get(pid)
        if entry is not None:
            if (entry["status"]["status_str"] != "success"
                    or entry["outputs"]["2"]["text"] != ["B", "A"]
                    or entry["prompt"][2]["1"]["inputs"] != options):
                raise RuntimeError("真实配对插件执行、顺序或输入保留检查失败")
            return
        time.sleep(.1)
    raise TimeoutError("配对插件未返回本地抽取结果")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", required=True, type=Path, help="在 ComfyUI 主机上运行的 Better-CUI 程序")
    parser.add_argument("--archive", type=Path, help="已下载的固定版图库 ZIP，省略则下载并校验")
    parser.add_argument("--enable-site-search", action="store_true",
                        help="允许执行随机空列表时按工作流筛选条件查询外站。已有图片链接仍由原图库加载")
    parser.add_argument("--catalog", type=Path, help="旧节点目录，配合 --check --output 使用")
    parser.add_argument("--output", type=Path, help="新建合入实测图库声明的独立目录快照")
    parser.add_argument("--exercise", action="store_true", help="在 --check 临时后端额外提交一次内置文字列表")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--dest", type=Path, help="在 custom_nodes 中新建的插件目录")
    group.add_argument("--check", action="store_true", help="临时加载完整配对包，仅读取目录，不提交任务")
    args = parser.parse_args()

    if args.exercise and not args.check:
        parser.error("--exercise 只用于 --check 临时后端")
    if args.catalog or args.output:
        if not (args.check and args.catalog and args.output and args.output.suffix.lower() == ".json"):
            parser.error("采集节点目录需同时指定 --check --catalog 和 --output 新文件.json")

    def build(dest):
        install(dest, args.exe, args.archive, args.enable_site_search)

    if args.check:
        from h3_pair_catalog import capture
        with TemporaryDirectory(prefix="paired-gallery-") as temp:
            name = "DanbooruGalleryNode"
            info = capture(Path(temp), installer=build, classes=(name,),
                           exercise=exercise_list if args.exercise else None)[name]
            flag = info["input"]["required"]["random_mode"][1]
            if flag["better_cui_site"] is not args.enable_site_search or flag["better_cui_draw"] != 1:
                raise ValueError("服务端声明不符")
            if args.output:
                # 仅替换实测声明，不继承旧插件的输出类型或向快照伪造随机能力。
                original = json.loads(args.catalog.read_bytes())
                if any(original[name][k] != info[k] for k in ("output", "output_node", "output_is_list")):
                    raise ValueError("旧版图库的输出端口不匹配")
                original[name] = info
                with args.output.open("x", encoding="utf8") as stream:
                    json.dump(original, stream, ensure_ascii=False, separators=(",", ":"))
            print(f"paired gallery revision={REV[:8]} site_search={args.enable_site_search} submitted={int(args.exercise)}")
    else:
        build(args.dest)
