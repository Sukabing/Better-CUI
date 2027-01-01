# 图库搜索、固定选图与异常尺寸

![Rust 画布中两条已选提示词，右侧是对应的两张合成图和执行结果](board.png)

当图库只接出文字并且 ShowText 保存了一条非空正文时，「核对上次文字…」也能读取历史 PNG 画布中的单元素列表。具名副本须与正文一致。若有两份不同的文字，可以在 [ShowText 属性里比较并选用](embedded.md#核对-showtext-的两份记录)。多条结果不会被合并或自动取第一条。确认后创建的副本使用固定文字，不会恢复图片或重新执行随机抽取。

使用保存了随机开关和种子的旧工作流时，可在本机 ComfyUI 上安装[配对随机图库](gallery-pair.md)。空列表可按已保存的条件直接抽取。需要显式启用站点查询，运行前画布和属性会注明联网行为。已验证[双输出的真实小图推理](board-real.md)和[五个输出分支的参数](direct-matrix.md)。

## 从执行图恢复随机图库

打开 [API 样例](../examples/api/board-random.json)，或从只有执行图的历史记录恢复画布。对于已识别的图库布局，Better-CUI 会恢复旁路输入、随机开关、数量、种子、选图、筛选和搜索条件。十个 API 参数对应十一个画布控件。API 没有记录生成后的种子策略，恢复时使用 `fixed`。需要递增或随机换种子时可在属性中修改。上游连线仍优先于本地控件值。

![离线目录中从 API 恢复的图库，样例另加两项文字用于演示转换](board-api.png)

- **离线目录只有固定版**时，仍能导入带完整随机参数的执行图。已经选好图片或填入文字后，点「用已有列表转为固定版…」，核对数量后点「确认转换」。保留原列表、筛选和旁路连线，移除随机控件、种子和扩展版搜索设置。取消不会改变节点。确认后可按 Ctrl+Z 撤销。只有根画布且随机参数未接线时可用。打开、编辑和转换不会访问外部图库。
- **后端支持扩展布局**时，新建节点会沿用目录里的随机开关、数量、种子和策略默认值，并补齐图库编辑器所需的隐藏字段。导入旧固定列表会明确关闭随机开关，即使扩展版默认开启随机也会保留原列表。
- **仍需随机选图**时，可连接匹配的扩展版后端，或在固定版后端使用下方的「按条件抽取并运行」。若只想在已有候选中挑选，可选择列表抽取。

本机工作流记录的[插件版本](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/bd310af9b292da7a5b491c7b3c485d560a4857cf/py/danbooru_gallery/danbooru_gallery.py#L1728-L1753)只声明固定选图。[另外核对的上游提交](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/663897c74d5aabf4437ae31381c16328472dc8f5/py/danbooru_gallery/danbooru_gallery.py#L2069-L2094)同样未声明随机输入。前端测试在内存中按已保存的端口补充三个随机参数声明，并验证一份本机工作流在两种目录下的恢复。未运行原扩展的随机算法，未把模拟目录计入直接兼容率。[复测记录](board-api-test.txt)

## 运行时临时抽取

### 按搜索条件直接抽取

在根画布按 **Ctrl+Enter**，核对站点、搜索词、分级、页码或日期、提示词分类。打开弹窗不会自动搜索。点击 **按条件抽取并运行** 才会通过当前 ComfyUI 后端请求站点，不再等待缩略图预览或逐张点选。若有多个图库，逐个确认后才提交整批。需要先看图片时，请使用下方的手动预览入口。

- 弹窗初始使用节点保存的条件。修改后点 **恢复原始条件**，会取消进行中的手动搜索，清空临时预览，恢复站点、搜索词、分级、筛选、分类和打开窗口时的格式设置。恢复操作不联网，也不修改原图。标签留空且不限分级时，按钮旁会特别提示查询范围。全部不勾选与全部勾选均表示不限分级。
- 从筛选起始页开始，最多查询连续三页，每页最多处理 40 条记录。按帖子编号和原图地址去重。一次直接抽取只读一次黑名单和提示词过滤规则，所有页面共用这份设置。仅勾选部分分级时，未知或不匹配的条目会排除。
- 同一批次的各轮共用本次查询的新候选，按当轮种子无放回抽取 1 到 40 项。再次运行需要重新点击授权，结果随站点数据变化。候选不足、搜索失败或取消时不提交，也不会自动改用上次显示的文本。已发出的请求可能仍会完成。
- 弹窗显示首轮种子和更新方式。每次收到入队回执后才按策略更新，固定种子配合同一批候选会重复选中同一组条目。历史里的工作流保留当轮种子和候选，恢复后按列表抽取，不重新搜索。要重新按站点条件抽取，在属性面板关闭列表抽取后再次运行。
- 仅连接提示词输出时，跳过空提示词，只传帖子编号与提示词，不请求缩略图或原图。手动整页抽取和直接抽取遇到多个帖子共用原图时，纯文字任务保留按当前分类过滤后首个有文字的帖子，图片任务保留首个帖子。若完整画布仍有图片接线，原图地址会随候选进入任务元数据，后端在执行时读取被抽中的图片。分享历史或输出前请核对这些信息。
- 这里使用[原版搜索接口](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/bd310af9b292da7a5b491c7b3c485d560a4857cf/py/danbooru_gallery/danbooru_gallery.py#L1317-L1347)和 Better-CUI 的分批抽取规则。没有复现未知扩展的全站随机分布。「创建兼容副本」里使用 ShowText 旧文本的选项只用于固定提示词，不会随机选图。

使用 `cargo test gallery_direct_` 可离线检查空关键词、全分级、只连接提示词的场景，覆盖恢复查询、取消与候选同帧到达、四种种子策略和历史重编译。测试只用合成文本和进程内消息。

[隔离验证脚本](../scripts/compat/board_live.py)需要本机已准备好的 CPU 测试环境、`better_board_fixture` 和空闲端口 18221。先通过 `cargo test --release --no-run` 获取 Rust 测试程序的路径，再运行下面的命令。请把 `$testExe` 设为构建输出中带哈希的测试程序路径。

~~~powershell
.\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/board_live.py --test-exe $testExe
~~~

本轮在隔离服务用[合成样例](../examples/board-branches.json)回放了两次按钮点击，分别只接提示词、同时接图片和提示词。两次各访问三页，排除了重复编号、重复地址、黑名单与分级不符的条目。每批种子 42、43 分别抽到编号 102、101，下一种子为 44。四次排队均返回预期文本，两张色卡的颜色与抽取顺序一致，四份历史记录与实际执行吻合。缩略图请求为零，纯文本任务的候选与执行图均没有图片地址。验证过程只使用本机合成图库，没有访问线上图库。

### 列表过滤与详情补全

按[固定版的列表过滤](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/bd310af9b292da7a5b491c7b3c485d560a4857cf/js/danbooru_gallery/danbooru_gallery.js#L2187-L2222)和[详情补全逻辑](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/bd310af9b292da7a5b491c7b3c485d560a4857cf/js/danbooru_gallery/danbooru_gallery.js#L2238-L2297)，Gelbooru 列表中已命中黑名单的帖子不会再请求详情。已有分类但只有 `large_file_url` 时仍查询详情，优先采用 `file_url`。详情返回空数组时，沿用列表中通过分级和媒体地址检查的记录，允许使用 `large_file_url`，仍排除仅供预览的占位图。非空详情不含匹配 ID 时跳过该条，网络或响应格式错误会中止本页查询。Better-CUI 还会复查详情里新增的屏蔽标签，手动预览与运行时抽取共用这套规则。

[离线对照](../scripts/compat/board_hydration.py)需要 Node.js，将 [固定提交的原始 JS](https://raw.githubusercontent.com/Aaalice233/ComfyUI-Danbooru-Gallery/bd310af9b292da7a5b491c7b3c485d560a4857cf/js/danbooru_gallery/danbooru_gallery.js) 以未转换换行符的原始字节保存在本机，设置 `$js` 指向该文件。脚本核对 SHA-256 后只运行列表过滤、详情判断和地址选择函数，七条帖子和详情都在内存中生成。原版过滤后剩下 3、4、5、7 号，仅查询 3、4、7 号详情。3 号取得原图，4 号在详情中才出现屏蔽标签，7 号遇到空数组后保留列表中的图片。额外复查后保留 3、5、7 号。可选的 `--test-exe` 运行同一组 Rust 测试，无需启动服务。

~~~powershell
.\target\test-venv\Scripts\python.exe -B -s -X utf8 scripts/compat/board_hydration.py --js $js --test-exe $testExe
~~~

### 先预览一页再确认

![临时图库抽取窗口，绿色序号标出首轮选中的色卡](board-run.png)

原工作流保存了随机图库，但当前后端只支持固定列表时，可以只为本批任务选择候选页。此功能限根画布上已识别的 11 项扩展布局。原插件的全站随机算法仍需匹配版本的后端。

1. 在根画布按 **Ctrl+Enter**，优先排队用 **Ctrl+Shift+Enter**。首次运行可能先读取节点目录。弹窗会载入工作流中的站点、分级和筛选条件，打开窗口不会搜索。
2. 核对搜索条件后点击「搜索图片」。后端可能访问外部站点。绿色序号表示首轮抽取的图片及顺序，悬停查看提示词。按原图地址去重后，若当前页图片不够，需换页或修改条件再搜。
3. 点击「确认抽取并运行」。有多个图库时逐个确认，最后一次确认后才开始提交。中途点「取消运行」会丢弃全部临时候选，已经发出的搜索请求可能仍会完成。
4. 每次运行都从同一页按当次种子抽取。后端确认排队后，原工作流按原策略推进种子，原列表和搜索条件保持不变。任务快照含整页候选、提示词和查询设置，这些内容可能随历史和输出元数据一起保存，请在分享前检查。从历史恢复会得到带候选列表的快照。

手动搜索会加载缩略图。若整图只接提示词，确认运行时同样跳过空提示词，临时列表仅保留帖子编号和提示词，后端不会下载原图。两种运行方式都检查整张画布的接线。只要仍有图片接线，即使本次只选文字分支，后端也会下载抽中的原图。编辑时明确保存图片到列表的行为保持不变。

导出、子图内的图库和随机参数有接线的节点不启用这条路径。想在下次运行时沿用同一批候选，可改用[按种子从列表抽取](#按种子从列表抽取)。[本机验证记录](board-run-test.txt)

## 只运行图库的部分输出

如果工作流使用随机图库，而当前目录只支持固定列表，根画布上的「检查输出分支」会给需要选择候选页的输出显示「待确认」。打开窗口只检查本地数据。「全选可编译项」只勾选可直接编译的分支。

![合成图库的三个待确认输出与一个独立预览](board-branch.png)

1. 在根画布点「分支 → 检查输出分支…」，单独勾选需要的输出。也可以选中画布上的输出节点后执行「只运行选中的输出」。
2. 点击「核对图库」。在确认窗口顶部检查输出编号。多个输出共用的图库只确认一次，不会打开与这些输出无关的图库。
3. 检查分级后点击「搜索图片」。此操作可能通过后端访问外部站点。点「确认抽取并运行」后，执行图只包含选中的输出及其上游。完整画布仍会作为工作流元数据发送给后端，可能包含未选分支的内容。取消会丢弃候选，不会提交或推进种子。如果之前使用「接上并运行」新增了预览节点，可以用 Ctrl+Z 撤销新增节点。

![合成色卡示例确认只运行 2 号输出](board-branch-run.png)

按条件直接抽取或先预览一页均可，沿用[整批抽取](#运行时临时抽取)的历史记录规则。需要原插件的全站随机算法时仍需安装匹配版本。随机参数有接线、布局未知、图库位于子图定义内或候选页不足时，无法用这条路径替代。仅打开检查窗口不会写入候选，严格的 API 导出同样不会忽略未确认的图库。

### 离线试用

以下命令使用[示例画布](../examples/board-branches.json)和[四种节点的目录](../scripts/compat/board-branch-catalog.json)。图库本身、图像列表和提示词列表共三个输出需要选页，5 号独立预览不依赖图库，可直接编译。要实际搜索和排队需连接对应后端。

~~~powershell
$exe = '.\target\release\Better-CUI.exe'
$doc = 'examples\board-branches.json'
$cat = 'scripts\compat\board-branch-catalog.json'
& $exe $doc --catalog $cat --check-branches
& $exe $doc --catalog $cat --check --only-output 5
~~~

### 分支复测

隔离服务上两次只选 2 号预览，历史中目标列表均为 `["2"]`，执行图仅有 1 号图库和 2 号预览。两张 64 × 48 色卡按预期从绿色切换为蓝色。原画布的图库种子从 42 推进到 44，独立图库保持 42。未提交文本分支。原生窗口分别回放输出检查和图库确认，采样 7,211 次和 4,201 次，前端进程本地与非本地显存峰值均为 0 B。[完整记录](board-branch-test.txt)

只读复查需将 `BETTER_CUI_BRANCH_CATALOG` 指向对应后端的完整节点目录快照，`BETTER_CUI_TEXT_WORKFLOWS` 指向工作流目录。运行 `cargo test --release --locked gallery_branch_local_audit -- --nocapture`。原始 17 份工作流的整图直接编译结果仍为 12 份。5 个待确认输出来自同一份文件，使用合成候选复核编译，未运行外部站点随机算法。

## 修复被覆盖的随机开关

少数旧版图库把排队时的选图文本写进了随机开关。若 11 个位置值和具名副本吻合，且第一个位置出现了选图文本，属性面板会提示重新选择模式。点击「设为随机模式」或「设为固定模式」只替换开关的两份记录，保留第五项的选图、种子与连线。Ctrl+Z 可以恢复原值。打开文件时不会自动修复，未选择前会阻止编译这个异常节点。

固定版后端无法执行原扩展的站点随机选图。需要这一行为时请使用对应版本的插件。也可手动选择固定条目或启用下方的列表抽取。旧文件中被覆盖的开关文本可能含有临时选图，建议另存 JSON，保留来源文件。

## 搜索与选图

![由 CPU 绘制的图库窗口，隔离服务只提供两张合成图](board-search.png)

1. 连接安装了图库插件的 ComfyUI 服务，在「属性」中点「打开图库选图…」。选图器也可为「列表抽取」添加候选。打开窗口不发出请求。
2. 选择站点和分级，默认是 Danbooru 和一般级。查询支持逗号分隔的标签，标签内空格转成下划线。没有高亮的补全项时，按 Enter 或点「搜索图片」。请求经当前后端发出，插件可能访问外部站点。图片搜索调用后端的黑名单、标签过滤、帖子和缩略图代理接口。可选的[标签补全](#中英文标签补全)会单独请求后端。
3. 默认单选，点另一张会换选，再点已选图会取消。勾选底部「多选」可跨页选图，确认时按页码与网格顺序写入。关闭「多选」保留当前待选项，下一次点图时才清除其他待选项。这个开关只在本次应用会话内记忆，不改工作流或随机抽取数量。改变查询、站点或分级后重新搜索会清空待选项。悬停可看提示词，底部同步显示第一张的提示词。取消勾选所有分类等同全选。括号转义和下划线替换可以单独关闭。
4. 「追加到列表」跳过已有的同地址图片，保留手工编辑。「替换原列表」会替换当前选择。两种操作都支持一次撤销。取消或切换目标时不写入。搜索草稿和缩略图仅驻留内存，换页或关闭后释放相应图片。

本轮对照使用[固定版本的图库前端](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/bd310af9b292da7a5b491c7b3c485d560a4857cf/js/danbooru_gallery/danbooru_gallery.js#L2312-L2394)中的标签及提示词函数。每页请求 40 项，缩略图响应上限 8 MiB，CPU 解码后最长边 180 像素。仅接受两个站点的媒体域及子域。Gelbooru 详情使用帖子 ID 核对，缺少可用原图时不使用缩略图代替。获取屏蔽规则失败时整页停止。搜索未读取后端账号、收藏或登录信息。登录管理、收藏、动画媒体、站点私有镜像与联网服务的实际响应速度尚未验收。

## 查看原图

在手动选图网格里点击图片左下角的 **查看原图**。无需先选中，查看也不会切换待选状态。图片默认适应窗口，勾选 **放大查看** 后可以滚动查看细节。点击 **返回选图**、按 Esc 或点击遮罩回到原页，保留待选顺序和标签草稿。按条件运行的预览不显示这个按钮。

[固定版的查看按钮](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/bd310af9b292da7a5b491c7b3c485d560a4857cf/js/danbooru_gallery/danbooru_gallery.js#L3483-L3493)会新开浏览器页面。这里使用应用内 CPU 预览，点击才通过当前 ComfyUI 的 `image_proxy` 请求原图，后端可能访问站点。沿用原图优先、其次大图的顺序，不回退到缩略图。响应上限 32 MiB，显示原始宽高，解码后的预览长边最多 2048 像素。返回后仍在传输的请求可能继续，返回内容会被丢弃。同一选图窗口需等这次请求结束才能再次查看原图。

`cargo test --locked gallery_view_original` 使用临时回环端口及内存 PNG，检查原图代理地址、关闭后响应、放大和返回。小窗口用例在 480×350 的窗口检查竖图适应和放大时的实际绘制范围，确保返回按钮可见。上方 `board_hydration.py` 从校验过的原版源码提取点击处理，用本地函数记录打开的路径和事件冒泡，同时验证只有缩略图时不会打开图片。

## 逐图编辑和复制标签

在手动选图网格中点击缩略图右上角的 **编辑标签**，或右键点击图片。无需先选中图片。可按画师、作品、角色、常规、元信息五类修改标签。多个标签用空格分隔，标签内部保留下划线，例如 `blue_sky tree_(leaf)`。按上述顺序去重，沿用该页的提示词过滤规则。

- **复制标签** 使用编辑框里的当前内容和网格中的格式选项，勾选的分类只影响本次复制。全部取消勾选会包含五类。预览为空时复制按钮不可用。复制不会选中图片或修改列表。
- **应用到本图** 保留本次选图窗口内的修改。已选图片的提示词同步更新，选中顺序和原图地址不变。回到网格后，最终写入的分类由网格顶部的「提示词」选项决定。
- **重置标签** 从本次查询取得的原始标签还原编辑框。点击 **应用到本图** 确认，点 **放弃修改** 或按 Esc 保留上次应用的内容。编辑、复制和重置都不请求站点。
- 同一查询翻页保留逐图修改。换条件重新搜索或关闭选图器会清空草稿。仍需选图并确认追加或替换才能写入工作流。「用本页替换抽取候选」和运行时按种子抽取始终使用原始候选。

对照固定版本的[编辑入口](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/bd310af9b292da7a5b491c7b3c485d560a4857cf/js/danbooru_gallery/danbooru_gallery.js#L3470-L3481)、[复制和重置](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/bd310af9b292da7a5b491c7b3c485d560a4857cf/js/danbooru_gallery/danbooru_gallery.js#L2739-L2807)及[提示词格式](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/bd310af9b292da7a5b491c7b3c485d560a4857cf/js/danbooru_gallery/danbooru_gallery.js#L3086-L3102)。Rust 使用分类文本框并在应用时统一更新草稿，未实现编辑框内的联网补全。离线复测可运行 `cargo test --release --locked -- gallery_tags_`。测试仅捕获 egui 的复制命令，不改系统剪贴板。

## 中英文标签补全

![Rust 选图器显示两条测试标签和译名](board-hints.png)

勾选选图窗口顶部的「标签补全」后，在搜索框输入「蓝天」或英文标签前缀。在候选列表里点击一项，或按 ↑ ↓ 选择后按 Enter。选中标签会按当前格式设置处理下划线和括号，在光标前补上标签、逗号和空格，保留光标后的文字。按 Esc 收起候选，再按一次关闭选图器。补全本身不会搜索图片或改工作流。

补全默认关闭，每次重新打开选图窗口都需重新启用。开启后，输入停顿 200 毫秒且光标前的词达到两个 UTF-16 代码单元时，Rust 才向当前 ComfyUI 后端发送该词、所选站点和候选数上限 20。插件可能将该词转发给站点或记入服务日志。输入法尚未确认的组词不触发请求。不能联网或不想发送搜索词时保持关闭。

中文词走 `/danbooru_gallery/search_chinese`，普通标签走 `/danbooru_gallery/autocomplete_with_translation`。接口失败仍可手动输入和搜索。前端不将候选写入文件，关闭窗口后，已发出的请求可能还会在后端完成，响应不会应用到新窗口。[本机对照记录](board-hints-test.txt)

## 时间范围、起始页和分级

![带有时间与起始页筛选的固定版转换窗口](board-filters.png)

- **起始页** 填入正整数后点「搜索图片」，首轮查询直接从指定页开始。清空页码会回到第 1 页。翻页不会覆盖选定的起始页。
- **时间范围** 可以只填一端。按系统本地时间输入 `2024-03-01 00:30` 或 `2024-03-01T00:30`。与原版相同，比较完整时刻后，搜索标签取 UTC 日期。例如在 UTC+8 时区，这个起点会变成 `date:2024-02-29..`。换时区重新打开同一份文件，换算出的日期可能改变。结束时间早于开始时间时，不能搜索或提交这次修改。
- **分级** 支持多选，默认只选「一般」。全选和全不选都会请求所有分级。切换筛选方式或分级后重新搜索会清空待选项。选择「不限」只重置时间和页码。
- **仅保存筛选** 只把时间范围或起始页写入当前工作流的 `filter_data`，保留选择列表和其他扩展字段。追加、替换或转成固定版时，也会同时写回改过的筛选。每次确认可以单独撤销，取消会丢弃草稿。固定版节点只记住筛选，扩展版还可单独保存搜索条件。打开窗口不会自动请求图片或读取浏览器的全局偏好。

[筛选对照记录](board-filters-test.txt)包含本机合成测试、两种窗口的显存测量以及 80 组浏览器参数对照。测试直接调用校验过的插件包中的查询构造代码，不向站点发送这些请求。服务器最终如何处理日期和标签，取决于对应站点及插件。

## 载入搜索条件与整页抽取

对于有 11 个控件的扩展版节点，打开选图窗口后点「载入节点条件」，可恢复搜索词、站点、分级、起始页或日期范围、提示词分类。该操作会取消尚未完成的搜索，清空窗口内待选项和预览，原节点保持不变。请先核对分级，仍需手动点「搜索图片」或按 Enter 才会搜索。站点、分类或分级格式无法识别时不会载入。搜索条件保存在工作流中，分享文件、历史和生成结果前请检查敏感内容。

- **只改搜索设置**　载入后修改任一条件，点「保存搜索条件」。候选、种子、随机参数和连线不变。下划线和括号格式只在本窗口生效。转成固定版时不会保存扩展版搜索字段。
- **从整页中抽取**　固定版后端连上根画布的扩展版随机节点后，在属性点「搜索抽取候选…」，核对条件并搜索。所有缩略图加载成功后，保持没有待选项，点「用本页替换抽取候选」。这会按地址去重，替换整个原列表并启用列表抽取，保留原搜索条件。一次 Ctrl+Z 可恢复原列表和模式。若去重后少于抽取数量，窗口会保留本页，节点不变。
- **从多页中挑选**　先点「启用列表抽取」，然后「编辑抽取候选…」。手选各页需要的条目再追加或替换。整页替换只处理当前页，勾选了单张图片时不能使用。

运行时只在已保存的候选里按种子抽取。需要更新候选时重新打开选图器搜索。[本机回归记录](board-query-test.txt)

## 按种子从列表抽取

![种子 42 从两项候选中抽取第二项](board-draw.png)

使用固定版图库后端时，可让 Better-CUI 从自己选定的候选中抽取。每次抽取都使用节点的数量和种子，不自动搜索站点。这个选项会改变候选来源，无法复现定制插件的站点随机算法。只想保存原始工作流时无需启用。

1. 连接固定版图库后端并选择有随机控件的根画布节点。在属性中点「启用列表抽取」。节点的控件、搜索设置、端口和已有连线都会保留。可按 Ctrl+Z 撤销，或点「关闭列表抽取」保留当前候选并退出。
2. 点「编辑抽取候选…」打开选图器，搜索并追加或替换条目，也可以在下方直接添加文字。打开窗口不会发起请求。点击搜索时会经后端访问图库。运行时后端可读取抽中条目的图片地址。**工作流元数据包含完整候选列表和原始搜索设置**，分享工作流或生成结果前请核对。
3. 设置 `random_count` 和 `seed`。抽取数量应为正整数且不超过候选数。列表按位置无放回抽取，内容相同的两项仍算两个位置。节点用绿色标出本次选择及输出次序，属性面板列出前八个序号。相同列表、顺序、数量和种子得到相同结果。
4. `control_after_generate` 可固定、递增、递减或随机更换种子。预览和导出不推进种子，每次后端确认排队后才推进。历史记录保留当次种子与全部候选。仅导出 API 时，固定版图库收到这一轮选中的条目。

仅支持已验证的 11 项扩展布局和固定版目录。随机参数接线、候选不足、空条目、数组与具名表冲突、切换到随机版后端等情况会阻止编译。切换到对应的扩展版后端时请先关闭此选项。模式以 `properties.better_cui_gallery_draw` 保存，原版浏览器不会执行 Better-CUI 的列表抽取。建议使用新文件名另存。

[两项候选示例](../examples/board-draw.json)使用隔离服务专有的合成图片标识。种子 42 抽出第二项，种子 43 抽出第一项。[测试记录](board-draw-test.txt)包括原版固定列表的执行参数对照、实际两次排队、历史回读和本地副本检查。

## 将扩展版图库转为固定版

![在 Rust 选图器中确认转换，蓝色描边表示已选](boardfix-dialog.png)

当节点启用了随机选图，当前后端却只有固定版时，按 Ctrl+Shift+F 定位节点。需要每次重新抽图的工作流应继续使用匹配的后端。要固定输出，可以按以下步骤操作。

1. 在根画布节点属性中点击「选图并转为固定版…」。打开窗口不查询站点。已有固定条目时可直接点「用原列表转为固定版」。纯文字条目可以先在属性中添加。
2. 原列表为空时，搜索并选中至少一张图片，再点「确认转为固定版」。原列表有内容时，可以选「追加并转为固定版」或「替换并转为固定版」。只有点击确认后才会更改当前文档。不会自动保存或排队。
3. 转换保留图片与提示词两个旁路输入、输出接线和筛选数据。随机开关、数量、种子、生成后的种子设置、搜索条件和站点设置会从节点中移除。高度超过 65,536 时会提示按 938 像素写回。Ctrl+Z 一次还原整次修改，Ctrl+Y 重做。

只支持已验证的 11 项扩展布局和固定版后端。遇到随机参数有接线、具名表与数组不一致、端口顺序未知或自动连线设置非空时会停止。子图内的节点可能被外层参数引用，暂不提供转换入口。编辑期间换页、换节点、换服务器或后端声明不再匹配时，草稿不会写回。

[转换验证记录](board-conversion-test.txt)包含原版固定列表与转换结果的执行图对照、重新保存、合成图片执行和本机文件的离线编译。后端无法按原逻辑随机抽图时，改为固定条目会改变输出，不能算作随机模式兼容。

## 编辑已保存的列表

打开[示例](../examples/board.json)，单击图库节点内的「编辑列表」或正文，属性面板会显示每一项。可以调整顺序、编辑提示词、移除条目或添加纯文字条目。点击画布空白处后可用 Ctrl+Z 撤销、Ctrl+Y 重做。撤销后仍在同一画布且 ID 和类型不变的节点保持选中。删除、类型替换和跨作用域跳转不会把原选区套到其他节点上。

- 打开和编辑时只读取文档。运行带有图像地址的条目时，插件后端可能访问外部服务。示例的两个标识只在项目隔离服务中有效。纯文字条目在本次核对的插件中输出 1×1 的黑色占位图。
- 本机一份工作流保存的图库高度超过 116 万像素。高度大于 65,536 时，画布按上游初始高度 938 显示。视口、连线、选择和拖动按显示尺寸计算。打开、查看和适应画布不修改源文件。手动调整大小会按可见高度写回，撤销可恢复原值。
- 当前端识别到已启用的随机模式而后端目录缺少对应控件，底栏会显示版本不兼容。按 Ctrl+Shift+F 可以定位。需要原版站点随机选择时请使用匹配版本。需要保留扩展控件时，可以手动关闭随机模式并核对固定列表与随机控件的接线。需要用固定版前端重开时，请使用上方的转换步骤。
- 固定列表可搜索和追加。原插件的站点随机抽图仍依赖对应版本的后端。已核对的[上游 Python 声明与执行方法](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/bd310af9b292da7a5b491c7b3c485d560a4857cf/py/danbooru_gallery/danbooru_gallery.py#L1719-L1790)和[前端隐藏控件](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/bd310af9b292da7a5b491c7b3c485d560a4857cf/js/danbooru_gallery/danbooru_gallery.js#L56-L91)与本机扩展版有差异。扩展版参数顺序依据本机工作流，随机模式只通过模拟声明检查。其他版本的入队快照及远程图像获取行为没有验证。

## 验证

[搜索和窗口验证](board-search-test.txt)覆盖两种站点协议的合成数据、原版前端标签转换、Rust 逆序点击、重存、输出和撤销。测试插件只提供预设的站点响应和内存图片。测试期间没有向真实图库发出请求。

[验证记录](board-test.txt)包括原版控件和执行图对照、原始尺寸、窗口显存及独立 CUDA 回归。图库测试在内存中生成两张 64×48 纯色图，交给上游选图函数解析，验证两份提示词和两种颜色按相同顺序到达。固定版本的原版前端核对了双图、倒序、纯文字、空列表和旁路接线五组执行图。没有提交用户工作流。

单选与多选可用 `cargo test --locked gallery_manual_single_multi_and_session` 离线回归。测试在合成卡片上模拟实际按下与松开，检查换选、再次点击、取消重开、逆序多选、追加时保留原列表和切回单选。下方 `board_search.py` 从固定版提取[默认设置](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/bd310af9b292da7a5b491c7b3c485d560a4857cf/js/danbooru_gallery/danbooru_gallery.js#L2054)与[点击事件](https://github.com/Aaalice233/ComfyUI-Danbooru-Gallery/blob/bd310af9b292da7a5b491c7b3c485d560a4857cf/js/danbooru_gallery/danbooru_gallery.js#L3191-L3214)，在浏览器空白页面独立核对同一组选择与取消操作。重开时的偏好记忆和跨页草稿由本界面管理。

在[既有隔离测试环境](compatibility.md)中准备插件。脚本校验固定版压缩包的 SHA-256，只提取必要代码，不加载站点服务或安装额外插件。

```powershell
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/stage_board.py
```

若要复测列表抽取的显存，在仅有 [board-draw.json](../examples/board-draw.json) 的测试文件夹下使用巡检模式。下面以 `target/board-draw-demo` 为例。第一条回放显示离线画布和属性，第二条向隔离服务读取节点目录并显示执行图。两个入口都不会提交推理。

```powershell
New-Item -ItemType Directory -Path target/board-draw-demo
Copy-Item -LiteralPath examples/board-draw.json -Destination target/board-draw-demo
cargo run --release --locked --features metrics -- --probe-dir target/board-draw-demo --hidden --scene 1 root --inspect 1
cargo run --release --locked --features metrics -- examples/board-draw.json --api-preview --server http://127.0.0.1:18189 --probe --hidden
cargo build --release --locked
```

使用独立构建目录时，可运行 `python -B scripts/compat/board_search.py --test-exe $tests --exe $exe`。两个路径分别指向优化测试程序和同版普通可执行文件。脚本会确认测试名称被匹配，核对单选与多选切换、80 组筛选条件和重存前后的执行图。

执行浏览器对照前需要通过上方的准备步骤生成校验过的插件压缩包。启动 18189 测试服务时在已有白名单中加入 `better_board_fixture`。下列命令只提交内置示例，浏览器对照仅在本地重新序列化。也可在完整回归脚本中加入 `-Board`。

```powershell
$env:BETTER_CUI_TEST_SERVER='http://127.0.0.1:18189'
cargo test --release --locked -- board::tests tests::board_ history_selection gallery_ boardfix_ --test-threads=1
cargo test --release --locked --features metrics -- board_draw boardfix_ gallery_filter_save --include-ignored --test-threads=1 --nocapture
cargo build --release --locked
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/board.py
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/board_search.py
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/board_hints.py
cargo test --release --locked --features metrics gallery_hint -- --nocapture --test-threads=1
cargo run --release --locked --features metrics -- --board-search-probe --hidden
cargo run --release --locked --features metrics -- --board-conversion-probe --hidden
cargo test --release --locked --features metrics gallery_run_ -- --include-ignored --test-threads=1 --nocapture
cargo run --release --locked --features metrics -- --board-run-probe --hidden
cargo test --release --locked --features metrics -- gallery_branch --include-ignored --test-threads=1 --nocapture
cargo run --release --locked --features metrics -- --board-branch-probe --hidden
cargo run --release --locked --features metrics -- examples/board-branches.json --catalog scripts/compat/board-branch-catalog.json --check-branches --probe --hidden
cargo test --release --locked --features metrics -- gallery_api_ --test-threads=1 --nocapture
cargo build --release --locked --features metrics
.\target\test-venv\Scripts\python.exe -B -X utf8 scripts/compat/board_api.py --probe
cargo run --release --locked --features metrics -- --board-smoke --server http://127.0.0.1:18189 --probe
cargo build --release --locked
```

使用本机模型时，参见[图库副本的 Anima 预览复测和 beta57 安装方法](board-real.md)。
