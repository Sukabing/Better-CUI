"""为分镜兼容节点暂存固定版 MossPanelDataset，不注册其 Web 路由或其他节点。"""
import argparse
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.request import urlopen

REV = "89f12fe8ea22604d2e587695d669060ec4d26d3b"
URL = f"https://raw.githubusercontent.com/sepiablue-ai/ComfyUI-MossPanelDataset/{REV}/"
FILES = {
    "LICENSE": "4B22C3AE1C2D9D9CFE80247B5560934920B45557DEBCB57DB1F1D577691D985E",
    "dataset.py": "6D20BC26CDBE761E451344FBA1E9890392A341E6BF64115D566258CAE164B169",
    "composition.py": "A70B831AFF946727BCF46953A597CADA62A1749D68780B4BE28A90D9EAA293D9",
    "i18n.py": "D5BD00AF585D433D8259034456667B1A81DA0EAFC75A8D27B79952DD25FD4835",
    "data/layouts.json": "8316C6F4FB8887F35080740E74123ED81B123C071574F6DF82B5CFBE9899CB7E",
    "data/compositions.json": "C673D82DA4A51515A38FB3145E0C689222CA4DBE2A78E95294E62A72845E47EE",
    "locales/en/nodeDefs.json": "D67717B6F5BB47980431F5C97F38ED1A4C01412F7042E128C009E68FD9201E00",
}


def stage(package, source=None):
    """先核对全部文件，再一次性发布目录。仅显式选择联网时 source 才为空。"""
    package = package.resolve(strict=True)
    if not (package / "story.py").is_file():
        raise ValueError("--package 应指向已安装兼容包的目录")
    dest = package / "_panel_dataset"
    if dest.exists() or dest.is_symlink():
        raise FileExistsError("已有 _panel_dataset，请先自行检查当前版本")
    with TemporaryDirectory(dir=package) as tmp:
        work = Path(tmp) / "verified"
        work.mkdir()
        # 上游 __init__.py 会注册整套节点和预览 API，这里只需要布局编译函数。
        (work / "__init__.py").write_bytes(b"")
        for name, digest in FILES.items():
            if source is None:
                with urlopen(URL + name, timeout=30) as response:
                    data = response.read(2 << 20)
            else:
                data = (source / name).read_bytes()
            if sha256(data).hexdigest().upper() != digest:
                raise ValueError(f"文件摘要与固定版本不一致 {name}")
            path = work / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        work.rename(dest)
    return dest


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--package", type=Path, required=True, help="含 story.py 的隔离兼容包目录")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--source", type=Path, help="本地上游源码目录，需保留发布版换行")
    group.add_argument("--fetch", action="store_true", help="从固定提交下载七个已知摘要的文件")
    args = parser.parse_args()
    stage(args.package, args.source)
    print(f"story_layout revision={REV} verified={len(FILES)}")
