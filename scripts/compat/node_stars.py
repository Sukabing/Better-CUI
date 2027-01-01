"""在临时多用户 ComfyUI 中对照原版 V2 收藏与 Rust 侧栏。收藏测试不提交任务。"""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.request import urlopen
from uuid import uuid4

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[2]
URL = 'http://127.0.0.1:18199'
KEY = 'Comfy.NodeLibrary.Bookmarks.V2'


def browser_check(account, mode):
    # 使用原版 store 生成文件夹和两条收藏，最后重新开浏览器，确认 Rust 操作已可见。
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True,
            args=["--disable-gpu", "--disable-background-networking"])
        page = browser.new_page(viewport={"width":1600,"height":1050}, locale="zh-CN")
        page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(URL + "/")
                   and "/prompt" not in r.request.url else r.abort())
        page.add_init_script(f"localStorage['Comfy.userId']={json.dumps(account)};localStorage['Comfy.userName']='镜头组'")
        page.goto(URL, wait_until="domcontentloaded")
        page.wait_for_function("()=>Boolean(window.app?.graph && window.LiteGraph?.registered_node_types?.EmptyImage)")
        page.wait_for_timeout(900)
        page.keyboard.press("Escape")
        page.wait_for_timeout(300)
        page.keyboard.press("n")
        page.wait_for_timeout(600)
        page.wait_for_function("""()=>{
          const pinia=document.querySelector('[data-v-app]')?.__vue_app__?.config.globalProperties.$pinia
          window.stars=pinia?._s.get("nodeBookmark")
          return Boolean(window.stars)
        }""",timeout=6000)
        result = page.evaluate("""async mode=>{
            if (mode !== 'reopen') {
                const folder=await stars.addNewBookmarkFolder(null,'分镜')
                await stars.addBookmark(folder+'EmptyImage')
                await stars.addBookmark('PreviewImage')
            }
            if (mode === 'reference') {
                // 独立账号在原版完成与 Rust 相同的最终操作，比较有序数组及完整样式对象。
                const folder = path=>({nodePath:path,isDummyFolder:true,category:path.slice(0,-1)})
                for (const path of ['其他窗口/','其他窗口/子级/Unknown','其他窗口2/Unknown',
                                   '分镜/补光/','分镜/补光/EmptyImage']) {
                    await stars.addBookmark(path)
                }
                await stars.updateBookmarkCustomization('分镜/',{icon:'pi-star',color:'#28a745'})
                await stars.renameBookmarkFolder(folder('分镜/'),'镜头')
                await stars.deleteBookmarkFolder(folder('其他窗口/'))
            }
            // 原版删除样式时把属性置为 undefined，Playwright 传回 Python 时会变成 None。
            // 使用原版提交设置所用的 JSON 表示，并另行核对两个账号各自的磁盘内容。
            if (mode === 'reference' && stars.bookmarksCustomization['其他窗口/'] !== undefined)
                throw Error('已删除的目录仍保留样式')
            return JSON.parse(JSON.stringify([stars.bookmarks,stars.bookmarksCustomization]))
        }""",mode)
        browser.close()
        return result


def check(root, exercise=None, *, mmaudio=False, compat=False, vhs=False):
    account = "shelf_" + uuid4().hex
    profiles = {account:"镜头组",account+"_ref":"原版对照", account+"_b":"原画组","default":"默认组"}
    user = root / 'user'
    user.mkdir()
    (user/'users.json').write_text(json.dumps(profiles),'utf8')
    for name in profiles:
        (user/name/'workflows').mkdir(parents=True)
        entries = [account+"/", "Missing", "Missing"] if name in (account,account+"_ref") else ["OtherType"]
        (user/name/'comfy.settings.json').write_text(json.dumps({
            KEY:entries, "Comfy.Locale":"zh", "BetterCuiCheck":{"v":[42]},
            "Comfy.NodeLibrary.BookmarksCustomization":{
                "分镜/":{"color":"#226699","future":[3]}, "分镜/补光/":{"icon":"pi-folder"},
                "其他窗口/":{"icon":"pi-file"}}
        }),'utf8')
    second = user/(account+"_b")/'comfy.settings.json'
    before = second.read_bytes()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',18199))
    plugins = root/'stage/custom_nodes'
    plugins.mkdir(parents=True)
    extra = []
    if compat:
        # 只复制仓库中的四个文件；不扫描或加载用户已有的 custom_nodes。
        if mmaudio:
            raise ValueError("兼容包检查不能加载静态测试声明")
        module = "better_cui_compat"
        (plugins/module).mkdir()
        for name in ("__init__.py", "h3.py", "mmaudio.py", "story.py"):
            (plugins/module/name).write_bytes((ROOT/"integrations"/module/name).read_bytes())
        extra = ["--whitelist-custom-nodes", module]
    if vhs:
        # 仅为 H3 的真实多片段回归引入 stage_vhs.py 固定版的 Python 与 H.264 格式。
        # 测试不联网，按 LF 校验源文件和相对路径，不复制用户插件、网页或字节码。
        from hashlib import sha256
        from stage_vhs import DEST
        if not compat:
            raise ValueError("VHS 对照需要同时启用兼容包")
        sources = sorted([DEST/"__init__.py", *(DEST/"videohelpersuite").glob("*.py"),
                          DEST/"video_formats/h264-mp4.json"], key=lambda f: f.as_posix())
        pinned = {p.relative_to(DEST).as_posix(): p.read_text("utf8").encode() for p in sources}
        digest = sha256(b"".join(k.encode()+b"\0"+v+b"\0" for k, v in pinned.items()))
        if digest.hexdigest() != "41f3716fee618caf9ef98855c71e9ffee4c803a1183902df1dedd883d4dc2495":
            raise ValueError("请核对 stage_vhs.py 固定版本的测试副本")
        for rel, data in pinned.items():
            copy = plugins/DEST.name/rel
            copy.parent.mkdir(parents=True, exist_ok=True)
            copy.write_bytes(data)
        extra.append(DEST.name)
    if mmaudio:
        # 仅准入 stage_mmaudio 生成的四份静态声明。先校验再写入全新的测试目录，
        # 避免复制已安装的推理代码、缓存字节码或用户扩展。
        from hashlib import sha256
        module = "better_mmaudio_fixture"
        source = (ROOT/"target/comfy-test/custom_nodes"/module/"__init__.py").read_text("utf8").encode()
        if sha256(source).hexdigest() != "7bed6c7718cc39b7cf146a7945fcd4d16351dc2460835689bb0dc4bb6924d0f2":
            raise ValueError("MMAudio 测试声明与审核版本不同")
        (plugins/module).mkdir()
        (plugins/module/"__init__.py").write_bytes(source)
        extra = ["--whitelist-custom-nodes",module]
    env = {**os.environ, "TEMP":str(root), "TMP":str(root), "PYTHONDONTWRITEBYTECODE":"1",
           "PYTHONUTF8":"1", "PYTHONPATH":str(ROOT/'target/test-venv/Lib/site-packages')}
    with (root/'log').open('xb') as stream:
        server = subprocess.Popen([sys._base_executable,'-B','-s','target/comfy-test/main.py',
            '--cpu','--multi-user','--listen','127.0.0.1','--port','18199','--base-directory',
            str(root/'stage'),'--disable-all-custom-nodes',*extra,'--disable-auto-launch',
            '--user-directory',str(user),'--input-directory',str(root/'input'),
            '--output-directory',str(root/'output'),'--temp-directory',str(root/'tmp'),
            '--database-url','sqlite:///:memory:'],cwd=ROOT,env=env,stdout=stream,
            stderr=subprocess.STDOUT,creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            for _ in range(160):
                if server.poll() is not None:
                    raise RuntimeError((root/'log').read_text('utf8')[-1000:])
                try:
                    with urlopen(URL+"/users",timeout=2) as response:
                        assert json.load(response)["users"] == profiles
                        break
                except OSError:
                    time.sleep(.5)
            else:
                raise TimeoutError("测试服务未启动")
            # 复用完全隔离的服务生命周期，测试回调只收到随机的本轮用户。
            if exercise is not None:
                return exercise(user, account, env)
            expected = [account+"/","Missing","Missing","分镜/","分镜/EmptyImage","PreviewImage"]
            assert browser_check(account,"create")[0] == expected
            reference = browser_check(account+"_ref","reference")
            ref_data = json.loads((user/(account+"_ref")/'comfy.settings.json').read_bytes())
            assert [ref_data[KEY], ref_data["Comfy.NodeLibrary.BookmarksCustomization"]] == reference
            assert reference[0] == [account+"/","Missing","Missing","镜头/","镜头/EmptyImage",
                                    "PreviewImage","其他窗口2/Unknown","镜头/补光/","镜头/补光/EmptyImage"]
            assert reference[1]["镜头/"] == {"color":"#28a745","future":[3],"icon":"pi-star"}
            print("original_folder rename=ok delete=ok style=ok child_style_keys=",list(reference[1]),flush=True)
            print("original_bookmarks folder=ok nested=ok root=ok",flush=True)
            subprocess.run(["cargo","test","--locked","--offline","--release","--features","metrics",
                "shelf_server_stars","--","--ignored","--nocapture"],cwd=ROOT,check=True,
                env={**env,"BETTER_CUI_STARS_USER":account})
            data = json.loads((user/account/'comfy.settings.json').read_bytes())
            assert data["BetterCuiCheck"] == {"v":[42]}
            assert [data[KEY], data["Comfy.NodeLibrary.BookmarksCustomization"]] == reference
            print("folder_disk order=exact styles=exact deleted_style=absent other_settings=kept",flush=True)
            assert second.read_bytes() == before and browser_check(account,"reopen") == reference
            print("original_reopen exact=true unknown_and_duplicate=kept customization=kept other_user=unchanged submitted=0")
        finally:
            if server.poll() is None:
                server.terminate()
            server.wait(timeout=30)


if __name__ == "__main__":
    with TemporaryDirectory(prefix="better-cui-stars-") as tmp:
        check(Path(tmp))
