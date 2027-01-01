# 原版快捷键管理的离线对照

本页记录 ComfyUI 前端 1.58.5 在 Edge 159.0.4402.78 上的行为。Better-CUI 的本地入口和适用范围见[快捷键速查](viewport.md#快捷键速查)。两个程序的设置各自独立。

## 如何复测

在仓库根目录，使用已安装原版前端包和 Playwright 的测试环境，并确保本机有 Edge。

~~~powershell
& .\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/keybindings.py
~~~

[对照脚本](../scripts/compat/keybindings.py)加载本机前端静态资源和[合成节点声明](../scripts/compat/delete_nodes.json)。浏览器上下文拦截所有请求并关闭 WebSocket。设置页的读写由内存字典应答，不启动后端，不读取浏览器个人资料。脚本会销毁上下文，重新创建一个空白上下文，只复用内存中保存的两项键位设置。共核对 10 次键位设置写入，任务提交次数为 0。

## 原版回放结果

按 **Ctrl+,** 打开设置，选择「快捷键」。以下操作以「锁定画布」和「解锁画布」为例。脚本直接检查原版画布的 `read_only`，从而验证按键执行了对应命令。

| 操作 | 观察结果 |
| --- | --- |
| 双击单绑定的「锁定画布」，在录入框按 Esc | 仍显示 h，弹窗保留 |
| 在录入框按 Alt，再按 Ctrl+W | 先显示 Alt，随后出现浏览器保留键警告和「仍然保存」。点「取消」没有写入 |
| 把 h 改为 v | 弹窗显示占用命令 `Comfy.Canvas.Unlock`。「覆盖」后原来的解锁命令为空 |
| 先重置锁定，再重置解锁 | 第一次只恢复 h，第二次才恢复 v |
| 将「固定/取消固定选中项」从 p 改为 Alt+Shift+X | 取消的默认项保留画布范围，新绑定没有范围字段。单行重置可还原 |
| 把 h 改为 z，再给同一命令添加 Alt+Shift+X | 新增时录入框为空，保存按钮禁用。完成录入并保存后两个绑定同时存在 |
| 新建浏览器上下文后按 h、z、v、Alt+Shift+X、v | 画布锁定状态依次为关、开、关、开、关。输入框聚焦时按 z 只输入文字 |
| 重置锁定行，再删除默认 h | 锁定命令保留且没有绑定。点「重置所有」需要再次确认，确认后 z 失效，h 和 v 恢复 |

## 保存格式与限制

原版提交到 `/api/settings` 的设置只记录相对默认绑定的变化。以下为把 h 改为 v 并确认覆盖时捕获的两个字段。

~~~json
{
  "Comfy.Keybinding.NewBindings": [
    {"commandId": "Comfy.Canvas.Lock", "combo": {"key": "v", "ctrl": false, "alt": false, "shift": false}}
  ],
  "Comfy.Keybinding.UnsetBindings": [
    {"commandId": "Comfy.Canvas.Lock", "combo": {"key": "h", "ctrl": false, "alt": false, "shift": false}},
    {"commandId": "Comfy.Canvas.Unlock", "combo": {"key": "v", "ctrl": false, "alt": false, "shift": false}}
  ]
}
~~~

对照本机前端包中的 `platform/keybindings/defaults.ts`、`keyCombo.ts` 和 `keybindingService.ts`，默认表声明 34 条绑定、30 个不同命令。绑定以按键名称和 Ctrl、Alt、Shift 三个布尔值区分，名称忽略大小写，Meta 归为 Ctrl。默认项可选 `targetElementId` 指定作用范围。例如 `Comfy.Canvas.ToggleSelected.Pin` 的 p 限于 `graph-canvas-container`。只按修饰键可以更新录入框，命令分发会忽略这种事件。

这次脚本使用中文界面与合成画布，未覆盖所有键盘布局、操作系统截获的组合键、插件自定义命令或预设文件导入导出。脚本没有确认保存浏览器保留键。
