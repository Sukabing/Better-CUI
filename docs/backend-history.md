# 加密连接与任务历史

## 连接后端

在「文件 → 后端地址」输入服务的最终地址，也可以在命令行指定。命令行示例中的域名和路径需换成自己的服务。

~~~powershell
.\target\release\Better-CUI.exe --server https://example.org/comfy
~~~

- 使用 `https://` 时，节点目录、提交、历史和媒体通过 HTTPS 传输，进度连接使用相同主机和路径前缀下的 WSS。网关需要转发 WebSocket 升级请求。进度不可用时继续通过原地址查询历史，实时预览可能缺失。
- 客户端直连指定地址，不自动跟随跳转。地址不能含账号、密码、查询参数或片段。使用 `http://` 会走明文 HTTP 和 WS，适合本机等可信环境。
- 默认使用平台证书库。如有自建 CA，可为本次启动指定一张 DER 格式的 CA 公钥证书，最大 1 MiB。这会替换本进程的默认根证书集合。不要传入私钥。证书在启动时读取，证书链与主机名仍需通过验证，不写入操作系统证书库。

~~~powershell
$previous = $env:BETTER_CUI_CA_CERT
try {
    $env:BETTER_CUI_CA_CERT = 'D:\certs\comfy-ca.der'
    .\target\release\Better-CUI.exe --server https://example.org/comfy
} finally {
    $env:BETTER_CUI_CA_CERT = $previous
}
~~~

## 当前工作流与任务详情

打开「任务」后，在全部任务、已完成、失败或已取消视图勾选「仅当前工作流」。服务按工作流顶层 `id` 匹配，再排序和分页。同一个 ID 的副本也会一起显示。重命名文件不会改变 ID。原图没有可用 ID 时不显示开关，程序不为筛选改写工作流。

- 切换至另一份带 ID 的工作流时，筛选随之切换并回到第一页。换到没有 ID 的图时恢复全部范围。进入「执行队列」会取消这项筛选，确保位置和[移动](queue-move.md)依据完整等待顺序。
- 历史中没有相应工作流 ID 的任务不会命中筛选。旧版接口无法按工作流查询。若后端忽略筛选并返回其他工作流，会显示错误，避免混入其他任务。
- 点击短任务编号可展开或收起详情。点击「复制任务 ID」复制完整编号。后端提供时间戳时显示本地创建、开始、结束时间和排队等待时长。失败项可复制错误摘要，包含可用的节点编号、节点类型、异常类型与消息。消息最多 4096 个字符，过长时会标记截断。程序不自动复制堆栈和节点输入。分享前请检查错误文字中是否有路径和个人信息。
- 「清空全部历史」始终作用于整个后端，包括筛选范围以外的任务。只想移除当前图的某几项时，请勾选后用「删除所选」并核对任务 ID。

## 管理历史

在「任务」中选择历史筛选或「全部任务」，点「管理历史…」。只有已完成、失败或已取消且本窗口已结束跟踪的任务可以勾选。切换分页、排序或筛选会放弃选择。

1. 删除指定记录时，勾选记录或全选本页，点「删除所选」，在下一步核对后端地址和任务 ID。若刷新后选中记录消失或状态变化，确认会失效。
2. **清空全部历史**会清空这个后端所有客户端的历史，包括未显示的页和后端收到请求前刚结束的任务。只有本窗口没有跟踪任务时才能确认。在收到回执前，本窗口暂停新提交。
3. 两种操作都不可撤销。确认前可以返回选择。客户端只发送 `POST /history`，不取消任务、不调用文件删除接口。记录移除后无法再通过该历史条目找回画布，请先保存需要的内容。后端仍可能按自身策略清理临时文件。

关闭面板不会撤回已发出的请求。切换后端需等待写入回执。服务响应成功后客户端会刷新列表，若连接中断请先核对实际结果，程序不会自动重发删除请求。

## 离线检查工作流

给 `--audit 目录 --check --catalog 快照.json` 指定同一份节点目录，即可对照整图和单独输出的编译结果。文件计数相互有重叠，不能相加。离线编译不会验证模型文件是否存在，也不保证执行成功。

| 项目 | 含义 |
| --- | --- |
| `compiled` | 按原图编译成功的文件数 |
| `api_exportable` | 完整 API 可导出的文件数，包含仅缺输出的草稿 |
| `root_outputs` / `direct` | 目录明确标记且当前启用的根输出总数，以及其中单独编译成功的数量 |
| `awaiting_page` | 单独编译未通过，预检提示需要确认图库候选的输出数，不计入直接通过 |
| `files_with_direct` / `additional_files` | 至少有一个根输出可单独编译的文件数，以及其中整图未通过的文件数 |
| `skipped_files` | 开关状态无法解析，未作分支判断的文件数 |

输出分支统计不猜测未知节点的功能，也不把子图定义直接视为实例。检查过程不会替你选择图库图片或修改工作流。

## 复测

[测试记录](backend-history-test.txt)使用 Windows x64。以下两个脚本依次运行，各自启动独立的 CPU ComfyUI，使用临时账号、内存数据库和合成图。需要本地测试环境 `target/comfy-test` 和 `target/test-venv`，包括 ComfyUI 依赖、aiohttp、Pillow 和 Playwright。TLS 测试还需要 OpenSSL 3。请保留本机 18199 和 18217 端口供测试使用。

~~~powershell
cargo build --release --locked
.\target\test-venv\Scripts\python.exe -B scripts/compat/tls_backend.py
.\target\test-venv\Scripts\python.exe -B scripts/compat/history_remove.py
~~~

离线演示只使用四条内存样例。截图路径需要尚不存在，隐藏窗口测量需要 Windows 计量版。

~~~powershell
cargo build --release --features metrics --locked
.\target\release\Better-CUI.exe --history-remove-probe --render history.png
.\target\release\Better-CUI.exe --history-remove-probe --hidden
.\target\release\Better-CUI.exe --video-probe-hidden examples/timing.mp4
~~~

![历史删除二次确认演示](history-confirmation.png)
