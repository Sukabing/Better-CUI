"""在临时 CPU 后端用原版 1.58.5 的中文搜索弹窗核对类名顺序与拖线选槽。

只载入内置渐变图。禁止外部访问和任务提交，--test-exe 可将相同目录与结果
交给 Rust 离线对照。原始列表保留前端虚拟节点和蓝图，classes 仅含后端类。
"""

import argparse
from importlib.metadata import version
import json
import os
from pathlib import Path
import subprocess
import tempfile

from playwright.sync_api import sync_playwright

from port_disconnect import ROOT, backend, capture, get


TEST = "app::picker::tests::browser_search_rank"
QUERIES = (
    "", "image", "preview", "preview image", "imgeinvert", "图像", "预览图像",
    "save image", "destination", "image blend", "ImageCompositeMasked", "reverse colors",
    "ImageInvert", "ImageBlend", "GetImageSize", "Reroute", "PreviewAny", "Note",
    "PrimitiveNode", "加载图像", "反转", "load image", "ksamplr", "ImageBatch",
    "ImageStitch", "KSampler", "image1", "zzzzzxx999",
)
# 两个 IMAGE 输入同名类型时只呈现一行。另查真正的第一兼容端口不在 0 的情况。
CONNECT = {"ImageCompositeMasked": 0, "ImageBlend": 0, "ImageUpscaleWithModel": 1}
# 与 search_sizes_reference 的常用类回归共用短名单。--sizes 另外保存整个隔离目录，
# 将通用布局覆盖范围与回归中要求逐项相等的节点分开。
COMMON_SIZES = (
    "ImageInvert", "GetImageSize", "ImageCompositeMasked", "KSampler", "SaveImage",
    "PreviewImage", "LoadImage", "VAEEncode", "VAEDecode", "ImageBlend", "ImageBatch",
    "ImageStitch", "ImageScale", "ImageScaleBy", "ImageScaleToTotalPixels",
    "ImageUpscaleWithModel", "ImageToMask", "SaveImageAdvanced", "EmptyImage",
    "PreviewAny", "CLIPTextEncode", "LoadImageMask", "UNETLoader", "CLIPLoader",
    "DualCLIPLoader", "VAELoader",
)
STORES = """() => {
    const el = [...document.querySelectorAll('[data-v-app]')]
      .find(e => e.__vue_app__?.config.globalProperties.$pinia)
    return el?.__vue_app__.config.globalProperties.$pinia._s
}"""


def open_frontend(browser, base, *, empty_weights=False, locale="zh-CN"):
    page = browser.new_page(locale=locale, viewport={"width": 1440, "height": 900},
                            service_workers="block")

    def intercept(route):
        url = route.request.url
        if not url.startswith(base + "/") or "/prompt" in url:
            route.abort()
        elif empty_weights and url.endswith("/assets/sorted-custom-node-map.json"):
            route.fulfill(json={})
        else:
            route.continue_()

    page.route("**/*", intercept)
    page.goto(base + "/", wait_until="domcontentloaded")
    page.wait_for_function("""() => !!window.app?.canvas && !!window.LiteGraph?.registered_node_types?.EmptyImage""")
    page.evaluate(f"() => {{ window.searchStores = {STORES} }}")
    page.wait_for_function("""() => searchStores()?.get("nodeFrequency")?.isLoaded
        && searchStores()?.get("nodeDef")?.nodeDefsByName?.ImageCompositeMasked""")
    page.wait_for_timeout(1500)
    if page.locator("[role=dialog]").count():
        page.keyboard.press("Escape")
        page.wait_for_timeout(380)
    # 类名徽标只影响显示。蓝图没有徽标，需同时对照各行的可见标题。
    page.evaluate("async () => {await app.ui.settings.setSettingValue('Comfy.NodeSearchBoxImpl.ShowIdName',true)}")
    return page


def open_picker(page, mode):
    fixture = json.loads((ROOT / "examples/gradient.json").read_bytes())
    start = page.evaluate("""async doc => {
        await app.loadGraphData(doc, true, true)
        const c = app.canvas
        c.ds.scale = 1; c.ds.offset[0] = 145; c.ds.offset[1] = 180
        c.deselectAll(); c.setDirty(true, true)
        const [x, y] = app.graph.getNodeById(1).getOutputPos(0)
        return [x + 145, y + 180]
    }""", fixture)
    page.wait_for_timeout(350)
    blank = (640, 100)
    if mode == "blank":
        # 原版按指针按下/抬起的间隔识别双击，零延迟 dblclick 可能被合并。
        page.mouse.move(*blank)
        page.mouse.click(*blank, delay=32)
        page.wait_for_timeout(80)
        page.mouse.click(*blank, delay=32)
    else:
        page.mouse.move(*start)
        page.mouse.down()
        page.mouse.move(*blank, steps=10)
        page.mouse.up()
    page.wait_for_function("() => document.activeElement?.closest('[role=search]') && document.querySelector('#results-list')",
                           timeout=7000)
    page.wait_for_timeout(350)


# 服务返回每一项的稳定类名，同时逐行核对实际弹窗的标题和类名徽标。
# 拖线筛选先取明确匹配，再在末尾补通配，最后截断到 64 项。空画布空词用独立常用表。
READ = """([mode, query]) => {
    const defs = searchStores().get('nodeDef'), f = defs.nodeSearchService
    const filters = mode === 'image' ? [{filterDef: f.inputTypeFilter, value: 'IMAGE'}] : []
    const list = !query && !filters.length ? defs.topNodeDefs : f.searchNode(query, filters, {limit:64})
    const rows = Array.from(document.querySelectorAll('#results-list [role=option]'))
    const ids = rows.map(e => e.querySelector('[data-testid=node-id-badge]')?.textContent)
    const mismatch = list.findIndex((n,i) => n.display_name !== rows[i]?.querySelector('.truncate')?.textContent
        || (!n.name.startsWith('SubgraphBlueprint.') && ids[i] !== n.name))
    return {names:list.map(n=>n.name), count:rows.length, mismatch,
            bad:mismatch < 0 ? null : [ids[mismatch], rows[mismatch]?.innerText?.slice(0,90)]}
}"""


def read(page, mode, query, catalog):
    page.locator("[role=search] input").first.fill(query)
    # Vue 在下一次绘制前更新列表。先让浏览器把输入事件和高亮文字渲染完。
    page.evaluate("() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done())))")
    result = page.evaluate(READ, [mode, query])
    raw = result["names"]
    assert result["count"] == len(raw) == len(set(raw)) <= 64 and result["mismatch"] == -1, (
        mode, query, result["count"], result["bad"], raw[:5])
    return dict(mode=mode, query=query, raw_classes=raw, classes=[k for k in raw if k in catalog], slot=None)


def choose(page, case):
    page.keyboard.press("Enter")
    page.wait_for_function("() => !!app.graph.getNodeById(7) && !document.querySelector('#results-list')")
    doc = capture(page)
    node, = [n for n in doc["nodes"] if n["id"] == 7]
    edge, = [e for e in doc["links"] if e[3] == 7]
    assert node["type"] == case["raw_classes"][0] == case["query"]
    assert edge[1:4] == [1, 0, 7] and edge[5] == "IMAGE" and edge[4] == CONNECT[case["query"]], edge
    assert node["inputs"][edge[4]]["link"] == edge[0]
    case["slot"] = edge[4]
    print(f"connect={node['type']} slot={edge[4]} rows={case['raw_classes'].count(node['type'])}", flush=True)


def sizes(page, catalog):
    # 只实例化本次禁用插件的隔离后端内置类。这里测量刚创建且未入图的默认尺寸；
    # 动态控件展开、上传图片或接线后可能重新计算尺寸。
    before = capture(page)
    out = page.evaluate("""names => {
        const sizes = {}
        for (const name of names) {
            try {
                const node = LiteGraph.createNode(name)
                if (node && node.size.length === 2 && Array.from(node.size).every(x=>Number.isFinite(x) && x>0))
                    sizes[name] = Array.from(node.size)
            } catch {}
        }
        return sizes
    }""", list(catalog))
    after = capture(page)
    assert before["links"] == after["links"] and before["nodes"] == after["nodes"]
    missing = sorted(set(catalog) - set(out))
    print(f"detached_sizes={len(out)}/{len(catalog)} missing={missing}", flush=True)
    assert not missing
    return out


def collect(page, catalog, weights, browser, base):
    status = page.evaluate("""() => {
        const d=searchStores().get('nodeDef'), f=searchStores().get('nodeFrequency')
        const search=d.nodeSearchService
        const input=[{filterDef:search.inputTypeFilter, value:'IMAGE'}]
        const exact=search.searchNode('',input,undefined,{matchWildcards:false}).map(n=>n.name)
        const all=search.searchNode('',input).map(n=>n.name)
        return {visible:d.visibleNodeDefs.map(n=>n.name), top:d.topNodeDefs.map(n=>n.name),
                weights:Object.fromEntries(f.nodeNamesByFrequency.map(k=>[k,f.getNodeFrequencyByName(k)])),
                exact, all}
    }""")
    assert weights == status["weights"]
    exact, all_matches = status["exact"], status["all"]
    wildcards = all_matches[len(exact):]
    assert all_matches[:len(exact)] == exact and "PreviewAny" in wildcards and "Reroute" in wildcards
    print(f"input_IMAGE exact={len(exact)} wildcard={wildcards} total={len(all_matches)}", flush=True)
    cases = []
    for mode in ("blank", "image"):
        open_picker(page, mode)
        for query in QUERIES:
            cases.append(read(page, mode, query, catalog))
        if mode == "blank":
            page.keyboard.press("Escape")
            page.wait_for_selector("#results-list", state="detached")
            page.wait_for_timeout(250)
        else:
            for i, query in enumerate(CONNECT):
                # 回车后原版可能悬停等待落位，下一轮必须从全新的浏览器上下文起拖。
                active = open_frontend(browser, base) if i else page
                if i:
                    open_picker(active, mode)
                added = read(active, mode, query, catalog)
                existing = next((c for c in cases if c["mode"] == mode and c["query"] == query), None)
                if existing is None:
                    cases.append(added)
                else:
                    assert existing == added
                choose(active, existing or added)
                if i:
                    active.close()
    by = {(c["mode"], c["query"]): c["raw_classes"] for c in cases}
    assert by["blank", ""] == status["top"] and by["image", ""] == all_matches[:64]
    assert by["image", "ImageCompositeMasked"] == ["ImageCompositeMasked"]
    assert "ImageCompositeMasked" not in by["image", "destination"]
    assert by["image", "preview"][-1] == "PreviewAny"
    assert by["image", "Reroute"] == ["Reroute"]
    for mode in ("blank", "image"):
        for q in ("reverse colors", "imgeinvert"):
            assert by[mode, q] == ["ImageInvert"]
        assert by[mode, "预览图像"] == ["PreviewImage"]
        assert not by[mode, "zzzzzxx999"]
        print(f"mode={mode} empty={len(by[mode,''])} top={by[mode,''][:5]}", flush=True)
    return dict(catalog=catalog, weights=weights, visible=status["visible"], cases=cases)


def control(browser, base, empty):
    # 第二个上下文替换静态权重为 {}，第三个只切换界面语言。两个对照均不改测试主页面。
    page = open_frontend(browser, base, empty_weights=empty, locale="zh-CN" if empty else "en-US")
    result = page.evaluate("""() => {
        const d=searchStores().get('nodeDef'), f=d.nodeSearchService
        return {top:d.topNodeDefs.length,
                input:f.searchNode('',[{filterDef:f.inputTypeFilter,value:'IMAGE'}],{limit:5}).map(n=>n.name),
                zh:f.searchNode('预览图像',[],{limit:5}).map(n=>n.name)}
    }""")
    print(f"control={'no_weights' if empty else 'en-US'} result={result}", flush=True)
    if empty:
        assert result["top"] == 0 and result["input"] and result["zh"] == ["PreviewImage"]
    else:
        assert result["top"] == 64 and not result["zh"]
    page.close()


def blueprints(base):
    """隔离后端的蓝图 ID 随绝对路径变化，必须和浏览器取自同一个服务。
    仅保留发行包里的公开模板，离线回放不需要读取个人 subgraphs 或访问服务。
    """
    entries = {}
    for key, row in get("/global_subgraphs", base).items():
        if row["source"] != "templates" or row["info"]["node_pack"] != "comfyui":
            continue
        assert len(key) == 64 and all(c in "0123456789abcdef" for c in key)
        item = get("/global_subgraphs/" + key, base)
        assert item["name"] == row["name"] and isinstance(item["data"], str)
        entries[key] = dict(name=row["name"], info=row["info"], data=item["data"])
    assert entries, "缺少后端发行包的蓝图"
    return entries


def verify(base, folder, args):
    catalog = get("/object_info", base)
    weights = get("/assets/sorted-custom-node-map.json", base)
    assert len(catalog) == 698 and weights.get("LoadImage")
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
                                     args=["--disable-gpu", "--disable-background-networking"])
        print("frontend", version("comfyui-frontend-package"), "Edge", browser.version, flush=True)
        page = open_frontend(browser, base)
        dims = sizes(page, catalog)
        if args.sizes:
            args.sizes.parent.mkdir(parents=True, exist_ok=True)
            args.sizes.write_text(json.dumps(dims, ensure_ascii=False), encoding="utf8")
        data = collect(page, catalog, weights, browser, base)
        data["sizes"] = {name: dims[name] for name in COMMON_SIZES}
        page.close()
        control(browser, base, True)
        control(browser, base, False)
        browser.close()
    assert not get("/history", base)
    queue = get("/queue", base)
    assert not queue["queue_running"] and not queue["queue_pending"]
    data["blueprints"] = blueprints(base)
    names = [name for case in data["cases"] for name in case["raw_classes"]]
    builtin = [name for name in names if name.startswith("SubgraphBlueprint.")]
    assert builtin and all(name.removeprefix("SubgraphBlueprint.") in data["blueprints"] for name in builtin)
    print(f"blueprints={len(data['blueprints'])} occurrences={len(builtin)} unique={len(set(builtin))}", flush=True)
    count = len(data["cases"])
    fixture = args.output or folder / "rank.json"
    fixture.parent.mkdir(parents=True, exist_ok=True)
    fixture.write_text(json.dumps(data, ensure_ascii=False), encoding="utf8")
    if args.test_exe:
        env = dict(os.environ, BETTER_CUI_SEARCH_RANK=str(fixture.resolve(strict=True)))
        proc = subprocess.run([args.test_exe.resolve(strict=True), "--ignored", "--exact", TEST, "--nocapture"],
                              check=True, env=env, stdout=subprocess.PIPE, timeout=120)
        output = proc.stdout.decode("utf8", errors="replace")
        print(output, flush=True)
        assert "1 passed" in output and f"search_rank cases={count} rows={len(names)}" in output
    print(f"search_rank_reference cases={count} catalog={len(catalog)} weights={len(weights)} "
          f"rust={int(args.test_exe is not None)} submitted=0")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请勿关闭断言")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-wmi", action="store_true")
    parser.add_argument("--test-exe", type=Path, help="可选 Rust 测试程序")
    parser.add_argument("--output", type=Path, help="保留本次隔离目录、内置蓝图与排序快照，仅供本地复测")
    parser.add_argument("--sizes", type=Path, help="另存中文界面未入图节点的初始宽高")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="better-search-rank-") as tmp:
        with backend(Path(tmp), args.no_wmi, port=18232) as base:
            verify(base, Path(tmp), args)
