# 从端口断线和接回分支

打开 [reroute-branches.json](../examples/reroute-branches.json)，找到左侧的背景色节点。在它的 IMAGE 输出圆点按住 **Ctrl+Alt** 再按鼠标左键，三条边会立即断开。两条经过分线点的边会保留线头和共用的分线点。直连节点 8 的那条边没有分线点，需单独重接。

- 把背景色输出拖回公共分线点，节点 5 和 7 同时接回。拖到其中一个末端，只接回经过它的分支。
- 在输入圆点执行同样的快捷操作，只影响该输入。已悬空时会清掉对应线头，其他分支仍使用的分线点会保留。
- 在按下鼠标之后松开修饰键，可以直接继续拖线。**Ctrl+Z** 可分别撤销重接和断线，**Ctrl+Y** 可重做。

## 原版对照

使用 Windows 上的 Edge 无头窗口、ComfyUI 0.45.0 CPU 后端、前端 1.58.5 的 LiteGraph 画布。脚本通过浏览器鼠标键盘事件复现操作，检查按下瞬间和操作结束时的工作流，再让原版重新打开 Rust 保存的图。标准示例初始为 7 条普通边、0 条悬空边、3 个分线点。共用末端一项在打开前将两条分支改为共用第 2 个点。

| 操作 | 普通边 | 悬空边 | 分线点 |
| --- | ---: | ---: | ---: |
| 断开节点 1 的输出 | 4 | 2 | 3 |
| 单独断开节点 5 的首个输入 | 6 | 1 | 3 |
| 断开输出，再拖回末端 2 | 5 | 1 | 3 |
| 断开输出，再拖回公共点 1 | 6 | 0 | 3 |
| 共用末端，断开输出后拖回末端 2 | 6 | 0 | 1 |
| 断开输出，再清除节点 5 的悬空输入 | 4 | 1 | 2 |
| 断开输出，移动公共点 | 4 | 2 | 3 |
| 断开输出，保持鼠标按下直接拖到节点 5 | 5 | 2 | 3 |

Edge 159.0.4402.78 实测 8 组按下状态、8 组操作结果和 8 份回读全部匹配。单按 Ctrl 和同时按 Ctrl+Alt+Shift 均未触发断线。脚本未提交推理任务。

对照按编号检查普通边、悬空边、分线点的父子关系、方向和坐标。移动用例把原版测得的位移交给 Rust。另有 5 个 Rust 测试通过，覆盖隐藏边和悬空边混用、无效引用回滚、共用末端，以及通过 egui 输入事件触发的断线、移动、重接、撤销和重做。原版对照范围限于这个示例和默认 LiteGraph 模式，未比较视口、像素或插件自定义控件。

## 复测

预先将 ComfyUI 放在 `target/comfy-test`，在 `target/test-venv` 安装其依赖和 Python Playwright，系统需已安装 Edge。测试会独占本机 18226 端口，使用临时用户目录，禁用自定义节点和工作流提交。`--no-wmi` 仅用于绕过本机 Python 查询系统信息时的阻塞，可按需移除。

```powershell
$build = cargo test --locked --release --features metrics --no-run --message-format=json
if ($LASTEXITCODE) { throw "测试程序编译失败" }
$tests = $build | ForEach-Object { $_ | ConvertFrom-Json } |
    Where-Object { $_.reason -eq "compiler-artifact" -and $_.profile.test -and $_.executable } |
    Select-Object -ExpandProperty executable -First 1
& $tests 'canvas::disconnect_port::' --test-threads=1
& .\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/port_disconnect.py --test-exe $tests --no-wmi
```
