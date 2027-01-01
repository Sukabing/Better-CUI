"""从已校验的插件包加载原版 JS 的标签转换、屏蔽和提示词函数。
仅在本机合成后端执行，禁止浏览器发出提交请求或跨站请求。
"""
import argparse
import json
import os
import subprocess
import tempfile
from hashlib import sha256
from pathlib import Path
from zipfile import ZipFile

from playwright.sync_api import sync_playwright

import compare as frontend
from compare import BASE, ROOT, compare
from stage_board import SHA


def selection_reference(js):
    """只提取已核验版本的默认值和原图点击处理，使用与 Rust 指针回归相同的顺序。"""
    return """async () => {
        const uiSettings = {""" + js[2053] + """};
        const imageGrid = document.createElement("div");
        const cards = [12, 13].map(id => {
            const wrapper = document.createElement("div");
            wrapper.className = "danbooru-image-wrapper";
            wrapper.dataset.postId = id;
            imageGrid.append(wrapper);
            return wrapper;
        });
        const trace = [];
        // 本次只比较点击后的网格选中状态，不调用标签解析、图片代理或节点回调。
        const updateSelectionData = () => trace.push(Array.from(
            imageGrid.querySelectorAll(".danbooru-image-wrapper.selected"),
            el => Number(el.dataset.postId)));
        const click = wrapper => ({""" + "\n".join(js[3190:3214]) + """}).onclick(new Event("click"));
        const [a, b] = cards;
        await click(a); await click(b); await click(b);
        uiSettings.multi_select_enabled = true;
        await click(b); await click(a);
        uiSettings.multi_select_enabled = false;
        await click(a);
        return trace;
    }"""


def reference(filters=False, manual=False):
    archive = ROOT / "target/board-pinned.zip"
    if sha256(archive.read_bytes()).hexdigest() != SHA:
        raise ValueError("请先执行 stage_board.py")
    with ZipFile(archive) as z:
        js = z.read(z.namelist()[0] + "js/danbooru_gallery/danbooru_gallery.js").decode().splitlines()
    if manual:
        return selection_reference(js)
    if filters:
        # 原样使用插件的复位页码、UTC 日期、分级编码和 URLSearchParams。
        # 只提供控件输入，不运行 fetch，避免将未验证的筛选发送到外部站点。
        return r"""cases => cases.map(({filter:filterState,mask}) => {
            const searchValue = 'blue sky, tree \\(leaf\\)', uiSettings = {};
            let currentPage = 0;
            const getSelectedRatings = () => RATING_VALUES.filter((_, i) => mask & (1<<i));
        """ + "\n".join([js[592], *js[2373:2394], js[2412], *js[2455:2475]]) + """
            return Object.fromEntries(params);
        })"""
    # 沿用原始函数，提供分类复选框和格式选项的默认值，移除凭据、联网及其他 DOM 逻辑。
    pieces = [(594, 594), (2159, 2221), (2249, 2249), (2258, 2262), (2292, 2297),
              (2319, 2394), (3087, 3102)]
    code = "\n".join("\n".join(js[start - 1:end]) for start, end in pieces)
    return """async () => {
        const get = async name => (await fetch('/danbooru_gallery/'+name)).json();
        const currentBlacklist = (await get('blacklist')).blacklist;
        const {filter_tags: currentFilterTags, filter_enabled: filterEnabled} = await get('filter_tags');
        const temporaryTagEdits = {}, hydrateGelbooruPost = async post=>post;
        const formattingDropdown = {querySelector:()=>({checked:true})};
        const getSelectedPromptCategories = ()=>['copyright','character','general'];
    """ + code + r"""
        const params = new URLSearchParams({
            source:'danbooru','search[tags]':convertTagsToApiFormat('blue sky, tree \\(leaf\\)'),
            'search[rating]':'general',limit:'40',page:'1'
        });
        const posts = await get('posts?'+params);
        const chosen = new Map();
        for(const post of posts) {
            if(!isPostFiltered(post)) chosen.set(post.id,{
                post_id:String(post.id), prompt:await buildPromptForPost(post),
                image_url:getBestImageUrl(post,false)
            });
        }
        return [...chosen.values()];
    }"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-exe", type=Path, help="使用已编译的 Rust 测试程序，适用于临时构建目录")
    parser.add_argument("--exe", type=Path, help="用于核对原版重存工作流的普通版 Better-CUI")
    args = parser.parse_args()
    if args.exe:
        frontend.EXE = args.exe.resolve(strict=True)
    # 使用独立构建目录时不要让测试和重开分别落到两次不同的 Cargo 构建。
    tests = ([args.test_exe.resolve(strict=True)] if args.test_exe
             else ["cargo", "test", "--release", "--locked"])
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp, sync_playwright() as pw:
        env = {**os.environ, "BETTER_CUI_TEST_SERVER": BASE, "BETTER_CUI_BOARD_CASES": tmp}
        for case in ("gallery_manual_single_multi_and_session", "gallery_search_clicks_and_execution",
                     "boardfix_gallery_execution", "gallery_filter_query_matrix"):
            result = subprocess.run([*tests, case], cwd=ROOT, env=env, check=True,
                                    stdout=subprocess.PIPE, text=True, encoding="utf8", errors="replace")
            if "1 passed;" not in result.stdout:
                raise RuntimeError(f"测试程序没有执行预期用例 {case}")
            print(case, "ok", flush=True)
        cases = json.loads((Path(tmp) / "filters.json").read_text("utf8"))
        doc = json.loads((Path(tmp) / "board-search.json").read_text("utf8"))
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        page = browser.new_page()
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(BASE + "/")
                   and "/prompt" not in r.request.url else r.abort())
        assert page.evaluate(reference(manual=True)) == [[12], [13], [], [13], [12, 13], []]
        print("gallery_selection_browser single=replace repeat=clear multi=grid_order switch=clear")
        page.goto(BASE + "/", wait_until="domcontentloaded")
        page.wait_for_function("() => !!window.app?.canvas && !!LiteGraph?.registered_node_types?.DanbooruGalleryNode")
        params = page.evaluate(reference(filters=True), cases)
        assert len(cases) == len(params) == 80
        for i, (case, original) in enumerate(zip(cases, params)):
            assert case["params"] == original, f"filter case {i}"
        print("gallery_filter_browser cases=80 fields=6 dates=match ratings=match pages=match")
        expected = page.evaluate(reference())
        assert [p["post_id"] for p in expected] == ["101", "102"]
        api = compare(page, Path(tmp), "board-search", doc)
        assert json.loads(api["1"]["inputs"]["selection_data"])["selections"] == expected
        print("gallery_browser filtered=match order=match tags=match original_urls=match")
        # Rust 从扩展版空列表开始选图。对照组从原生固定版开始，只填入上游生成的第一项。
        fixed = json.loads((ROOT / "examples/board.json").read_text("utf8"))
        fixed["nodes"][0]["widgets_values"][0] = json.dumps(
            {"selections": expected[:1]}, ensure_ascii=False, separators=(",", ":"))
        converted = json.loads((Path(tmp) / "converted.json").read_text("utf8"))
        node = converted["nodes"][0]
        assert node["inputs"] == fixed["nodes"][0]["inputs"]
        assert node["widgets_values"] == fixed["nodes"][0]["widgets_values"]
        assert node["size"][1] == 938 and len(node["widgets_values_named"]) == 3
        native = compare(page, Path(tmp), "board-fixed-native", fixed)
        assert compare(page, Path(tmp), "board-converted", converted) == native
        print("boardfix_browser native=match converted=match resaved=match")
        browser.close()


if __name__ == "__main__":
    main()
