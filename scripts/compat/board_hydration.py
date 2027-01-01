"""离线核对固定版图库的列表过滤、详情条件和原图按钮。站点、浏览器均以本地函数替身隔离。"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import subprocess

# 只接受 Aaalice233/ComfyUI-Danbooru-Gallery bd310af9 的原始文件字节。
# 提取的行不含原版 fetch、初始化或 UI 事件，详情由固定内存数据提供。
DIGEST = "15fbdc1ed959bcd4f1f087c46d234698dbf415a4f8d342daf724e7622c1f131f"
RUST_CASE = "board::posts::tests::gallery_gelbooru_filters_before_detail_and_prefers_full_size"
VIEW_CASE = "board::picker::viewer::tests::gallery_view_original_click_close_and_zoom"


def reference(path):
    data = path.read_bytes()
    if sha256(data).hexdigest() != DIGEST:
        raise ValueError("图库前端文件与固定版本不符")
    lines = data.decode("utf8").splitlines()
    code = "\n".join(lines[2158:2221] + lines[2248:2288] + lines[2291:2304])
    # 提取原版查看原图的 onclick。局部 window 只记录目标路径，既不开页面也不发请求。
    code += "\nconst view = post => ({" + "\n".join(lines[3485:3493]) + "}).onclick;\n"
    # 只提取原版解析详情数组的分支，确保空数组确实会触发列表回退。
    code += "\nconst unpack = data => {\n" + "\n".join(lines[2237:2241]) + "\n};\n"
    # 与 Rust 单测使用同一组编号。第 4 项在补全后才含有屏蔽标签，单独记录此差异。
    sample = """
        const currentBlacklist = ["skip"], originalPostCache = {}, requests = [];
        const posts = Array.from({length:7}, (_, i) => ({
            id: i+1, source_site:"gelbooru", rating:"g", file_ext:"png",
            tag_string_artist:"fixture", preview_file_url:"https://img3.gelbooru.com/preview.png"
        }));
        posts[0].tag_string = "SKIP";
        posts[1].tag_string_artist = "Skip";
        posts[2].large_file_url = "https://img3.gelbooru.com/sample.png";
        posts[4].file_url = "https://img3.gelbooru.com/known.png";
        posts[5].file_ext = "mp4";
        posts[6].large_file_url = "https://img3.gelbooru.com/fallback.png";
        const fetchOriginalPost = async id => {
            requests.push(id);
            return unpack(id === 7 ? [] : [{
                id, file_url:"https://img3.gelbooru.com/full.png", tag_string:"",
                tag_string_artist:"new", tag_string_meta:id === 4 ? "skip" : ""
            }]);
        };
        const visible = posts.filter(p => !isPostFiltered(p));
        const hydrated = await Promise.all(visible.map(hydrateGelbooruPost));
        const originals = hydrated.map(p => getBestImageUrl(p, false).split("/").pop());
        const temporaryTagEdits = {}, opened = [], window = {open:url => opened.push(url)};
        let stopped = 0;
        const event = {stopPropagation:() => ++stopped};
        const card = {id:12, preview_file_url:"https://cdn.donmai.us/thumb.png"};
        await view({...card, file_url:"https://cdn.donmai.us/sky.png"})(event);
        await view(card)(event);
        console.log(JSON.stringify({visible:visible.map(p=>p.id), requests, originals, opened, stopped,
            after_check:hydrated.filter(p => !isPostFiltered(p)).map(p=>p.id)}));
    """
    result = subprocess.run(["node", "--input-type=module"], input=code + sample,
                            capture_output=True, encoding="utf8", check=True, timeout=20)
    observed = json.loads(result.stdout)
    if observed != {"visible": [3, 4, 5, 7], "requests": [3, 4, 7],
                    "originals": ["full.png", "full.png", "known.png", "fallback.png"],
                    "after_check": [3, 5, 7], "stopped": 2,
                    "opened": ["/danbooru_gallery/image_proxy?url=https%3A%2F%2Fcdn.donmai.us%2Fsky.png"]}:
        raise RuntimeError("原版列表过滤、详情条件或文件选择不符")
    print("gallery_reference visible=3,4,5,7 details=3,4,7 original=full.png "
          "empty_detail=fallback.png after_check=3,5,7 view=original_only propagation=stopped")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--js", type=Path, required=True, help="bd310af9 的 danbooru_gallery.js")
    parser.add_argument("--test-exe", type=Path, help="可选的已构建 Rust 测试程序")
    args = parser.parse_args()
    reference(args.js)
    if args.test_exe:
        for case in (RUST_CASE, VIEW_CASE):
            result = subprocess.run([args.test_exe.resolve(strict=True), "--exact", case],
                                    check=True, capture_output=True, encoding="utf8", timeout=30)
            if "test result: ok. 1 passed;" not in result.stdout:
                raise RuntimeError("未运行相应的 Rust 回归用例")
        print("gallery_rust matched=true")


if __name__ == "__main__":
    main()
