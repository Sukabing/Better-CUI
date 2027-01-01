# 配对随机图库

保存过 `DanbooruGalleryNode` 扩展布局的工作流可以在 Better-CUI 中直接使用随机开关、抽取数量、种子和筛选条件。配对组件只安装在 **ComfyUI 主机**。它调用同一台机器上的 Better-CUI 程序处理候选，整个过程不打开新画布。

## 安装

需要可执行的 Better-CUI、支持本机 IPv4 回环 HTTP 的 ComfyUI 和[固定版图库](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/tree/bd310af9b292da7a5b491c7b3c485d560a4857cf)的 Python 依赖。请用独立的本机测试服务，不要与同名图库并装。安装脚本会校验上游 ZIP 的 SHA-256，保留图库模块、翻译文件、日志依赖和许可。上游为 MIT，新增配对代码为 GPL-3.0。这个安装只为 Rust 界面提供后端，未打包上游浏览器扩展和其他节点。

在仓库根目录执行下列 PowerShell 命令。`COMFY_TEST_ROOT` 指向另备的 ComfyUI 根目录，需已有 `custom_nodes`。目标目录必须尚不存在。安装器记录可执行程序的绝对路径，移动程序后需要重新装配。

```powershell
$py = ".\target\test-venv\Scripts\python.exe"
$exe = (Resolve-Path ".\target\release\Better-CUI.exe").Path
$dest = Join-Path $env:COMFY_TEST_ROOT "custom_nodes/paired_gallery"
& $py -B -s -X utf8 scripts/compat/pair_gallery.py --exe $exe --dest $dest
```

默认只允许从已有候选中抽取。需要从空列表直接运行搜索时，**在上面的安装命令末尾加 `--enable-site-search`**。启用后，执行随机空列表会将当前标签、分级和时间等筛选条件交给外部图库。关键词为空、分级全选或全不选时没有相应限制。手动搜索和已有图片地址的读取仍由上游处理。请勿把带有凭据或个人配置的服务开放给其他人。

重启服务，在 Better-CUI 刷新节点目录。旧固定版后端继续支持[运行时临时抽取](board.md)，不要求迁移。离线读取工作流、查看属性、导出 API 不会查询帖子。

## 执行方式

| 工作流设置 | 行为 |
| --- | --- |
| 关闭随机 | 沿用原节点的固定选图。旧固定画布补齐的随机开关为关闭 |
| 随机，已有候选 | 从现有列表按种子无放回抽取，无需站点搜索 |
| 随机，空列表 | 启用站点抽取后，从筛选起始页读取最多三页，按帖子编号和原图地址去重 |
| 随机，只有提示词消费者 | 只返回抽取的提示词，不下载缩略图或原图 |
| 随机，连接了图像输出 | 用固定版后端读取已选的图片，保持图片和提示词次序一致 |

随机模式每次抽取 1 至 40 项。Rust 使用与前端相同的黑名单、分类、标签过滤和抽取函数。相同种子只有在候选和顺序都相同时才保证相同结果。外部站点会更新，连续排队时每次重新检索。候选不足、参数损坏、服务拒绝或中断会结束本次抽取。历史中的执行参数保留原始查询，生成后的种子策略只保存在画布中。

配对进程通过标准流传递最多 8 MiB 的 JSON。服务器端口取自当前 ComfyUI 实例，Rust 固定访问 IPv4 回环地址，禁用代理和重定向。单次抽取子进程总超时 150 秒。收到中断会回收该子进程，已到达图库服务的 HTTP 请求可能仍会完成。

## 复测

在[测试环境](compatibility.md)和[图库测试夹具](board.md)准备好之后执行。安装检查独占回环端口 18229，实际加载固定版模块，不提交任务。第二条在 18231 使用合成画面、测试路由和真实队列，不访问外站。

```powershell
& $py -B -s -X utf8 scripts/compat/pair_gallery.py --exe $exe --check --enable-site-search
& $py -B -s -X utf8 scripts/compat/gallery_paired_live.py --exe $exe --no-wmi
```

给第一条命令增加 `--exercise` 可通过真正安装的插件提交一份仅含 A 和 B 的本地文字列表，检查种子 42 对应的 B、A 顺序和历史参数。

已有固定版本 ZIP 时可给安装检查或安装命令追加 `--archive 文件路径`。在第一条命令追加 `--catalog 旧目录.json --output 新目录.json`，将实际加载的图库声明合入一份新的离线目录。旧目录若来自[导演配对测试](direct-matrix.md)，可将新目录用于两项配对的联合审计。

实测 6 次成功、1 次按任务编号中断。核对 10 个执行参数、两张色卡的像素、纯文字、空条件、固定列表、已有候选及历史记录。原件只读核对了每个输出分支，详见[逐输出对照](direct-matrix.md)。历史中同类图库的 31 份 API 有 12 份使用有效的空列表随机模式，种子均不同，未保存各轮候选顺序。公开固定版未提供这套随机算法，因此无法证明与原扩展的采样分布相同。
