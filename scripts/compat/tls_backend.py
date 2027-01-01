"""用一次性本地 CA 验证真实 ComfyUI 的 HTTPS、WSS 和路径前缀。

只提交内置渐变示例，前端不打开窗口。临时证书、私钥、输出和配置都位于
本轮临时目录，不写系统证书库。需要 node_stars 的隔离环境和 OpenSSL 3。
"""
import argparse
import asyncio
from collections import Counter
import json
import os
from pathlib import Path
import shutil
import ssl
import subprocess
from tempfile import TemporaryDirectory

from aiohttp import ClientSession, ClientTimeout, WSMsgType, web
from PIL import Image

from node_stars import ROOT, URL, check


PORT = 18217
PREFIX = "/prefix"
BASE = f"https://localhost:{PORT}{PREFIX}"
TRUST = "BETTER_CUI_CA_CERT"


def certificates(folder):
    """签发仅匹配 localhost 的服务证书。用 IP 访问时应当独立地触发主机名检查。"""
    openssl = shutil.which("openssl")
    if not openssl and os.name == "nt":
        openssl = Path(os.environ.get("ProgramFiles", "C:/Program Files")) / "Git/usr/bin/openssl.exe"
    if not openssl or not Path(openssl).is_file():
        raise RuntimeError("请将 OpenSSL 3 加入 PATH")

    def run(*args):
        subprocess.run([openssl, *args], cwd=folder, check=True, stdin=subprocess.DEVNULL,
                       stdout=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW)

    key = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-noenc", "-sha256"]
    run("req", "-x509", *key, "-days", "1", "-subj", "/CN=Better-CUI temporary test CA",
        "-addext", "basicConstraints=critical,CA:true,pathlen:0",
        "-addext", "keyUsage=critical,keyCertSign,cRLSign", "-keyout", "ca.key", "-out", "ca.pem")
    run("x509", "-in", "ca.pem", "-outform", "DER", "-out", "ca.der")
    run("req", "-new", *key, "-subj", "/CN=localhost",
        "-keyout", "server.key", "-out", "server.csr")
    (folder/"server.ext").write_text(
        "basicConstraints=critical,CA:false\nkeyUsage=critical,digitalSignature\n"
        "extendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost\n", encoding="ascii")
    run("x509", "-req", "-days", "1", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
        "-CAcreateserial", "-extfile", "server.ext", "-out", "server.pem")
    server = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    server.load_cert_chain(folder/"server.pem", folder/"server.key")
    return server


class Loopback:
    """反代只连接本轮固定的回环服务。客户端地址、Host 和重定向不能更换上游。"""
    def __init__(self, session):
        self.session = session
        self.requests = []
        self.client = None
        self.job = None
        self.flags = False
        self.events = []
        self.images = 0

    async def http(self, req):
        route = req.path.removeprefix(PREFIX)
        self.requests.append((req.method, route))
        data = headers = None
        if req.method == "POST":
            # 夹具仅接受对应 WSS 会话的一次六节点无模型任务。
            data = await req.read()
            submitted = json.loads(data)
            types = Counter(n["class_type"] for n in submitted["prompt"].values())
            if (self.job is not None or not self.client or submitted["client_id"] != self.client
                    or types != Counter(EmptyImage=2, SolidMask=1, FeatherMask=1,
                                        ImageCompositeMasked=1, PreviewImage=1)):
                raise web.HTTPBadRequest(reason="Unexpected smoke prompt or WebSocket client")
            headers = {"Content-Type": "application/json"}
        target = URL + req.raw_path.removeprefix(PREFIX)
        async with self.session.request(req.method, target, headers=headers, data=data,
                                        allow_redirects=False) as resp:
            body = await resp.read()
            if resp.status == 200:
                if route == "/prompt" and req.method == "POST":
                    self.job = json.loads(body)["prompt_id"]
                if route == "/view" and body.startswith(b"\x89PNG\r\n\x1a\n"):
                    self.images += 1
            return web.Response(status=resp.status, body=body,
                                headers={"Content-Type": resp.headers["Content-Type"]})

    async def socket(self, req):
        self.requests.append(("GET", "/ws"))
        client = req.query.get("clientId")
        if not client or self.client is not None:
            raise web.HTTPBadRequest(reason="Expected a single WebSocket session")
        self.client = client
        # 先接通上游，再对 Rust 完成升级。极短的任务也应能收到起止事件。
        async with self.session.ws_connect(URL + "/ws", params={"clientId": client}) as upstream:
            downstream = web.WebSocketResponse()
            await downstream.prepare(req)

            async def pump(reader, writer):
                async for msg in reader:
                    if msg.type == WSMsgType.TEXT:
                        value = json.loads(msg.data)
                        await writer.send_str(msg.data)
                        payload = value.get("data", {})
                        if reader is upstream:
                            self.events.append((value.get("type"), payload.get("prompt_id")))
                        elif value.get("type") == "feature_flags":
                            self.flags = payload.get("supports_preview_metadata") is True
                    elif msg.type == WSMsgType.BINARY:
                        await writer.send_bytes(msg.data)
                    elif msg.type == WSMsgType.ERROR:
                        raise reader.exception()

            tasks = [asyncio.create_task(pump(upstream, downstream)),
                     asyncio.create_task(pump(downstream, upstream))]
            try:
                done, _ = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
                for task in done:
                    task.result()
            finally:
                for task in tasks:
                    task.cancel()
                await asyncio.gather(*tasks, return_exceptions=True)
                await downstream.close()
        return downstream

    def application(self):
        app = web.Application()
        app.router.add_get(PREFIX + "/ws", self.socket)
        app.router.add_post(PREFIX + "/prompt", self.http)
        for path in ["/object_info", "/prompt", "/queue", "/history/{job}", "/view"]:
            app.router.add_get(PREFIX + path, self.http)
        return app


async def invoke(exe, base, image, ca):
    # 根证书只通过测试子进程环境传入。即使外层已设置同名变量，负例也不继承。
    env = {k:v for k,v in os.environ.items() if k.upper() not in
           (TRUST, "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY")}
    env.update(TEMP=str(image.parent), TMP=str(image.parent), NO_PROXY="localhost,127.0.0.1")
    if ca is not None:
        env[TRUST] = str(ca)
    proc = await asyncio.create_subprocess_exec(
        exe, "--server", base, "--smoke", "--render", image, cwd=ROOT, env=env,
        stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT,
        creationflags=subprocess.CREATE_NO_WINDOW)
    try:
        log, _ = await asyncio.wait_for(proc.communicate(), timeout=60)
    finally:
        if proc.returncode is None:
            proc.kill()
            await proc.wait()
    return proc.returncode, log.decode("utf8", "replace").strip()


async def exercise(folder, exe):
    context = certificates(folder)
    # 负例必须真的到达 TLS 握手，否则 CLI 参数无效或端口不可达也会返回非零。
    hellos = []
    context.sni_callback = lambda _socket, name, _ctx: hellos.append(name)
    ca = folder / "ca.der"
    async with ClientSession(timeout=ClientTimeout(total=45)) as session:
        proxy = Loopback(session)
        runner = web.AppRunner(proxy.application())
        await runner.setup()
        try:
            await web.TCPSite(runner, "127.0.0.1", PORT, ssl_context=context).start()
            for label, base, trust in [("unknown_ca", BASE, None),
                                       ("wrong_host", BASE.replace("localhost", "127.0.0.1"), ca)]:
                image = folder / f"{label}.png"
                count = len(hellos)
                code, log = await invoke(exe, base, image, trust)
                if len(hellos) == count or code == 0 or image.exists() or proxy.requests:
                    raise RuntimeError(f"{label} 未在 HTTP 前拒绝连接 {proxy.requests} {log[-300:]}")
                print(f"{label}=rejected client_hello=ok http_requests=0", flush=True)
            image = folder / "trusted.png"
            code, log = await invoke(exe, BASE, image, ca)
            if code or "768×512 OK" not in log or not image.is_file():
                raise RuntimeError(f"可信连接异常 {proxy.requests} {log[-600:]}")
            with Image.open(image) as png:
                if png.format != "PNG" or png.size != (1440, 900):
                    raise RuntimeError("离屏渲染结果异常")
                png.verify()
            # 即使 HTTP 轮询可以取到结果，也必须有当前任务的真实双向 WSS 消息。
            events = [kind for kind, job in proxy.events if job == proxy.job]
            if (not proxy.job or not proxy.flags or proxy.images != 1
                    or ("GET", "/object_info") not in proxy.requests
                    or ("GET", "/history/" + proxy.job) not in proxy.requests
                    or not {"execution_start", "executing", "execution_success"}.issubset(events)
                    or events.index("execution_start") > events.index("execution_success")):
                raise RuntimeError(f"未完整覆盖 HTTPS/WSS {proxy.requests} events={events}")
            print("trusted_ca=ok prefix=/prefix catalog=ok submitted=1 history=ok "
                  "gradient=768x512 screenshot=1440x900", flush=True)
            print(f"wss=ok client_id=match feature_flags=ok job=match "
                  f"events={','.join(events)}", flush=True)
        finally:
            await runner.cleanup()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=ROOT/"target/release/Better-CUI.exe")
    binary = parser.parse_args().exe.resolve(strict=True)
    with TemporaryDirectory(prefix="better-cui-tls-") as tmp:
        check(Path(tmp), lambda user, _account, _env: asyncio.run(exercise(user.parent, binary)))
