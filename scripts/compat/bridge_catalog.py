"""将隔离 CPU ComfyUI 真实载入的四项声明补到离线快照副本，不触及用户服务。"""
import argparse
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.request import urlopen

from node_stars import URL, check

CLASSES = ("H3ConcatManifest", "MMAudioTimelineSampler", "MMAudioMuxToSource", "MossJSONPage")


def export(base, out):
    """仅合并原目录里不存在的节点。结果只适合离线编译，不能证明部署和推理成功。"""
    catalog = json.loads(base.read_text("utf-8-sig"))
    if not isinstance(catalog, dict) or out.suffix.lower() != ".json" or out.exists():
        raise ValueError("请指定有效目录和新的 JSON 文件")

    def inspect(user, account, env):
        with urlopen(URL + "/object_info", timeout=15) as res:
            live = json.load(res)
        added = 0
        for name in CLASSES:
            item = live.get(name)
            if not item or item["category"] != "Better-CUI/compat":
                raise RuntimeError(f"隔离服务未载入 {name}")
            if name not in catalog:
                catalog[name] = item
                added += 1
        data = json.dumps(catalog, ensure_ascii=False, allow_nan=False)
        with out.open("x", encoding="utf8") as stream:
            stream.write(data)
        print(f"bridge_catalog isolated={len(CLASSES)} added={added} replaced=0 submitted=0")

    with TemporaryDirectory(prefix="better-cui-bridge-") as temp:
        check(Path(temp), inspect, compat=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    export(args.base, args.out)
