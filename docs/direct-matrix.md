# 原图与兼容副本逐分支核对

2027-01-01 在 Windows x64 使用本机离线节点快照和普通版 CLI 复测。17 份原图里，14 份通过整图严格检查，另 3 份可生成通过检查的副本。**原图的 41 个启用根输出中，35 个可以直接导出。** 其余 6 个保持原有拦截。表中仅统计离线检查，不评估推理、真实素材可用性或原插件行为一致性。

| 样本 | 整图通过 | 根输出通过 | 有可用分支的图 | 已导出分支的节点计次 |
| --- | ---: | ---: | ---: | ---: |
| 原图 | 14/17 | 35/41 | 15 | 444 |
| 留存的兼容副本 | 5/5 | 17/17 | 5 | 144 |
| 本轮全部重建副本 | 6/6 | 21/21 | 6 | 169 |

共享上游按每个输出分别计数。三行是重叠样本。第二行的五份副本都能逐字节重建，整图和分支 API 也相等。第六份只修复根画布的 `outputs[*].links` 索引，原图本身即可编译。其整图和所有分支的 API 均保持一致。

| 处理项 | 原图可导出 | 重建后可导出 | 运行前核对 |
| --- | ---: | ---: | --- |
| H3 拼接 | 3/4 | 4/4 | 兼容节点要求将 `delete_sources` 和 `skip_signature_check` 均置为 `false`，原图只拦截涉及该节点的输出 |
| MMAudio 时间线 | 5/5 | 5/5 | [按实际接线读取帧率](timeline-wired.md)，保留两稿，整图与兼容副本的 11 节点 API 相等 |
| Moss 分镜 | 2/2 | 2/2 | 兼容模板与原版版式算法尚未直接对照 |
| 空图库 | 0/5 | 5/5 | 副本使用已保存文字，原图仍需确认候选。这份快照也把图库节点自身标为输出 |
| 文本草稿 | 无输出 | 1/1 | 接入开关并新增预览后才有根输出，请核对文本顺序和内容 |
| 仅修复索引 | 4/4 | 4/4 | 顶层边表及其余参数保持原样 |

六份对应原图中原本可导出的 14 个分支在副本中保持不变。7 个新增可导出分支包括原图受阻的 6 个和新建的 1 个预览。实际采用副本前应按[兼容说明](compat-copies.md)确认语义变化。

## 配对后端的额外对照

在单独的临时 CPU 服务加载[配对 Director 和拼接节点](h3-manifest.md)，只把这两个真实声明合入另一份离线目录。其余声明沿用快照。普通版和 metrics 版均得到以下结果。

| 目录 | 原件整图 | 原件根输出 | H3 原件根输出 | 已导出分支的节点计次 |
| --- | ---: | ---: | ---: | ---: |
| 默认兼容包 | 14/17 | 35/41 | 3/4 | 444 |
| 配对安装 | 15/17 | 36/41 | 4/4 | 457 |

配对目录中，原图的拼接分支含 13 个节点。整图执行参数与此前保留源片段的兼容副本只有 `delete_sources` 一项不同。原件保持勾选，副本保持关闭。5 个待选输出均来自空图库，另一份草稿没有输出。这里的目录是离线组合，未验证 1190 项能同时安装，也未将原图交给模型执行。

在仓库测试环境中，先设置 `$env:LOCAL_CATALOG` 为原快照路径，再用下列命令采集第二份目录。脚本独占回环端口 18229，结束后关闭子进程。后面的 `direct_matrix.py` 命令追加 `--paired-catalog $paired` 可复测这两行。

```powershell
$paired = Join-Path $PWD 'target/paired-object-info.json'
& .\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/h3_pair_catalog.py $env:LOCAL_CATALOG $paired
```

## 新标签和队列

在本地目录快照下逐份打开重建副本，执行新标签的代理控件迁移、整图编译、分段清单检查和提交前复核。6 份均通过，发往后端的请求数为零。比较原图推导出的处理方案、实际 API 图、输出节点和插件模块名。模块名相同并不能证明插件版本或运行行为相同。

在回环端口 18221 临时启动 CPU ComfyUI 0.45.0，加载隔离的测试节点。使用公开文本草稿回放 Rust 窗口的 Ctrl+Enter、关闭、再次 Ctrl+Enter 和「在新标签运行一次」。在后端校验之前计数，关闭时没有提交，确认后只有一次提交。四个节点执行成功，文字逐字一致，原标签的工作流和撤销历史保持原状。另测两种开关选项与固定图库文字的 CLI 执行，以及三种拒绝路径，不访问外部图库。测试覆盖真实队列和本地合成节点，不能代表生产插件及权重。

## 此前的兼容预览显存采样

使用同一份目录快照和 Windows metrics 版 CLI 复测上表。6 份能生成副本的原件逐一以隐藏窗口打开确认界面，每份持续 12 秒，共 16,764 次有效进程采样。逐窗口样本量为 2,186、2,540、2,025、2,057、5,256 和 2,700。6 个窗口的本地和非本地峰值均为 0 B，未对这些工作流发起推理。公开文本开关另测 3,255 次，两个峰值均为 0 B。使用的诊断版 SHA-256 为 `77931BBA56449331F47066EA209562BA4A49FFB3492A802E3A747394DBD61D49`。

## 此前的画布交互复核

发布配置的常规回归通过 783 项，失败 0 项。132 项条件测试默认跳过，按设备及目录另选专项执行。最终测试程序 SHA-256 为 `465A2F98A690413AD9BF9DCC8CA838E4E581F884D456988978ABC8FE709D19E5`。17 份原件的四项离线交互专项均通过。

- 28 个画布共 495 个节点，检查了 1,156 个参数位置。每幅画布三次查询，命中 244 个分组。
- 28 个画布含 11 个嵌套画布。逐个添加收藏并撤销，原文档一致。
- 12 个 LoRA 加载器包含 66 条已有记录，补全后可恢复原文档。
- 图库、分段拼接、时间线、混流和分镜五种表单分别按参数名搜索，均收窄至单个字段。

## 同轮混流与播放

[混流脚本](../scripts/compat/mux_sync.py)在上面的 metrics 程序上验证 MP4 微秒时基。24 fps 的 37 帧 WAV 样本曾从 74,000 点缩短到 73,968 点。在 48 kHz 下，本次读回 74,000 点和 75,275 点（30000/1001 fps、47 帧）。两种帧率各测等长、补静音和裁尾，视频包均未变化。另测 39 帧双 AAC，32 kHz 两路均为 52,000 点。

使用 3840×2160、24 fps、1,500 帧的合成片保留原声并混入第二音轨，视频与原声包未变。两条 48 kHz 音轨对应的 14 和 13 个脉冲离线偏移均为 0 点。用真实默认声卡零增益回放，CPU 解码 1,500 帧，预览 1920×1080，跳帧 0，14 个闪帧与片尾均命中。设备回调消费 3,000,000 点，显示最大间隔 60.20 ms，最大起始偏移 18.33 ms。前端 23,613 次采样的本地及非本地峰值均为 0 B。未测物理输出延迟。此处声卡测试程序 SHA-256 为 `A680D5E163131B2EDE88D72ECB47969805ACB189ECC0C98862C84952BF374EF7`，随后修改了图库按钮测试的查找范围并加入兼容预览命令行测量，不涉及设备和混流逻辑。

## 仅在本机复测

本次普通版 CLI 的 SHA-256 为 `df21a449f922c2c46a2d3ba9372dc5aba3a90fcc1ecb34bc916f92cd8f22f599`。

在项目根目录指定可执行文件、节点快照、原图和历史副本目录。两个工作流目录应分别只含各自的样本，使用与上次相同的节点快照。以下环境变量由本机填写，原始数据不随仓库发布。

~~~powershell
python -B -s -X utf8 scripts/compat/direct_matrix.py `
  --exe .\target\release\Better-CUI.exe `
  --catalog $env:LOCAL_CATALOG --workflows $env:LOCAL_WORKFLOWS `
  --copies $env:LOCAL_COPIES --temp-root .\target\direct-0101\matrix
~~~

[脚本](../scripts/compat/direct_matrix.py) 以 `--check --export-api` 检查每份图，对每个启用的根输出单独追加 `--only-output ID`，并与 `--audit --check` 的计数对照。待图库确认数来自批量审计。严格检查失败时不能留下导出文件。成功时从目标反向检查上游节点和端口，分支不能夹带无关节点。若整图也通过，分支内每个节点均与整图对应条目比较。H3 执行图还要检查两项保护开关。

该脚本针对确定性执行图。若出现动态状态开关、列表字面量、随机提示词或会变化的文件名，需先扩展校验方法。只统计快照中声明为输出且启用的根节点，不含子图内部单独目标、禁用项或旁路。程序只打印聚合统计。临时重建和执行图在本轮结束时清理，前后核对原图、历史副本及目录快照的 SHA-256。

脚本可另加 `--probe-exe $metrics`，对每份成功重建的原件执行 `--compat-copy … --catalog … --probe --hidden`。只使用带 metrics 的 Windows 程序。每个隐藏窗口都要取得有效的进程显存样本且本地和非本地峰值均为零。桌面合成器、后端及其他进程不在此范围内。

下列检查中，`$tests` 指向 `cargo test --release --features metrics --no-run` 生成的测试程序。联机脚本使用仓库本地测试环境中的 ComfyUI、better_cui_fixture 和 better_board_fixture。

~~~powershell
$env:BETTER_CUI_COPY_DIR = $env:LOCAL_WORKFLOWS
$env:BETTER_CUI_COPY_CATALOG = $env:LOCAL_CATALOG
& $tests --ignored --exact app::recovery::tests::offline_copy_preflight --nocapture
$env:BETTER_CUI_TEXT_WORKFLOWS = $env:LOCAL_WORKFLOWS
$env:BETTER_CUI_IMPORT_CATALOG = $env:LOCAL_CATALOG
& $tests --ignored --nocapture --test-threads=1 parameter_query_local_workflows lora_completion_local_graphs favorite_local_scopes section_local_all_graphs
& .\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/recovery_live.py --exe $exe --test-exe $tests --no-wmi
& .\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/mux_sync.py --exe $metrics --device-test $tests --uhd
~~~
