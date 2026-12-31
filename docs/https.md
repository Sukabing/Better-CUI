# 连接 HTTPS 后端

在「文件 → 后端地址」输入 ComfyUI 服务的完整地址，例如 `https://studio.example.org/comfy`。命令行也接受相同的地址。

```powershell
.\target\release\Better-CUI.exe --server https://studio.example.org/comfy
```

填写服务根地址，保留反向代理前缀。不要追加 `/object_info`、`/ws`、账号密码、查询参数或片段。地址只在当前窗口生效。运行任务、上传和保存到后端都会发送数据，请先核对服务地址。

| 输入地址 | 读取节点目录 | 实时预览 |
| --- | --- | --- |
| `http://127.0.0.1:8188` | `http://127.0.0.1:8188/object_info` | `ws://127.0.0.1:8188/ws` |
| `https://studio.example.org/comfy` | `https://studio.example.org/comfy/object_info` | `wss://studio.example.org/comfy/ws` |

每次运行会自动为实时预览附加独立的 `clientId`。HTTPS 和 WSS 都按系统信任设置验证证书和主机名。客户端不会自动跟随重定向，也不会在加密连接失败后重试明文连接。本机开发仍可使用 HTTP，明文连接只适合可信网络。

## 常见问题

- **目录可以读取，任务没有实时进度。** 检查反向代理是否在相同前缀的 `/ws` 路径支持 WebSocket 升级。无法升级时仍会定期通过原后端查询历史和队列。此时能看到最终结果，但没有中间预览。
- **提示证书错误。** 检查网址是否和证书一致、服务是否提供完整证书链，以及当前系统是否信任签发机构。客户端没有跳过验证的开关。
- **收到 3xx 或登录页面。** 直接填写服务的最终地址。需要浏览器登录、额外认证头或客户端证书的代理暂不支持。

## 本机复测

`cargo test --locked backend::transport` 检查地址、端口、代理前缀、重定向和读取超时。运行 `pwsh -File scripts/test-https.ps1` 可在本机回环地址测试 HTTPS 和 WSS 握手。脚本临时生成证书，先验证默认客户端拒绝连接，再由测试客户端单独信任本轮根证书并读取目录和进度消息。脚本不会将证书加入系统信任库。
