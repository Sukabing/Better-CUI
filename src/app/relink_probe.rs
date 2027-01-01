//! 用合成图反复拖动并撤销，与桌面窗口共用真实输入路径。每轮核对拓扑，
//! 监控渲染时不读取用户文档、不向后端排队，也不把机器上的指针移到窗口。
use super::*;
use egui::{Event, Modifiers, PointerButton, RawInput, pos2};

const WARMUP: usize = 4;
const CYCLE: usize = 32;
const LAYOUT_MODES: usize = 10;

/// 场景由独立诊断入口选择，不能根据正在编辑的文档猜测要注入哪组事件。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scene {
    Relink,
    Floating,
    Reroute,
    Stacked,
    Legacy,
    Unpack,
    Fanout,
    Clipboard,
    Instances,
    Failures,
    Triggers,
    LoraList,
    Layout,
    Marquee,
    BadgeReveal,
    Primitive,
    Pinch,
    Hand,
    Shelf,
    BatchGrid,
    Folders,
    Resize,
}

#[derive(Clone, Copy)]
pub(crate) struct Replay {
    frame: usize,
    scene: Scene,
    // 菜单回放使用上一帧的真实控件中心，避免依赖 DPI 或字体宽度。
    hits: [Option<Pos2>; 3],
}

impl Replay {
    /// 分线手柄回放专门覆盖扩展接线。仅在隔离探针上下文中开启，避免改变用户设置。
    pub(super) fn needs_reverse(self) -> bool {
        self.scene == Scene::Reroute
    }
}

mod batch_grid;
#[path = "relink_probe/hand.rs"]
mod hand;
#[path = "relink_probe/pinch.rs"]
mod pinch;
#[path = "relink_probe/shelf.rs"]
mod shelf;

impl App {
    fn replay(doc: V, scene: Scene) -> Self {
        let mut app = Self::new(doc, None, String::new());
        app.relink_probe = Some(Replay {
            frame: 0,
            scene,
            hits: [None; 3],
        });
        app
    }

    /// 内置栈只用来回放前端交互。没有后端地址，不会发送触发词或提交任务。
    pub(crate) fn trigger_example() -> Result<Self> {
        let mut app = Self::replay(
            parse(include_str!("../../examples/lora-stack.json"))?,
            Scene::Triggers,
        );
        app.canvas.triggers.probe = Some([None; 3]);
        app.canvas.focus_node = Some(5);
        Ok(app)
    }

    /// 在同一加载器上操作模型、独立 CLIP、表头、排序手柄与全选开关。
    pub(crate) fn lora_list_example() -> Result<Self> {
        let mut app = Self::replay(
            parse(include_str!("../../examples/lora-stack.json"))?,
            Scene::LoraList,
        );
        app.canvas.focus_node = Some(1);
        Ok(app)
    }

    fn lora_list_input(&mut self, raw: &mut RawInput, phase: usize) -> Result<()> {
        let node = &self.doc["nodes"][1];
        let bounds = crate::canvas::bounds(node);
        let z = self.canvas.zoom;
        let point = |x, y| (bounds.min + vec2(x, y)) * z + self.canvas.offset;
        let rows = &node["widgets_values"][2];
        // 5 帧一组。中间两帧只画预览，松手时最多写入一条历史。
        if phase < 25 {
            let k = phase / 5;
            let step = phase % 5;
            if step == 0 {
                ensure!(self.undo.len() == k, "LoRA 手势历史数量不正确，步骤 {k}");
                match k {
                    0 => ensure!(self.doc == self.saved, "LoRA 列表未恢复"),
                    1 => ensure!(
                        rows[0]["strength"] == 0.85 && rows[0]["clipStrength"] == "0.50",
                        "模型拖动错误"
                    ),
                    2 => ensure!(rows[0]["clipStrength"] == 0.4, "独立 CLIP 拖动错误"),
                    3 => ensure!(
                        rows[0]["strength"] == 0.94
                            && rows[0]["clipStrength"] == 0.44
                            && rows[1]["strength"] == 0.28,
                        "整组比例错误"
                    ),
                    _ => ensure!(
                        rows[0]["name"] == "muted" && rows[1]["name"] == "unit",
                        "排序错误"
                    ),
                }
            }
            if step == 3 {
                ensure!(self.undo.len() == k, "拖动过程中提前写入");
            }
            let (origin, delta) = match k {
                0 => (point(95., 169.5), vec2(100., 0.)),
                1 => (point(326., 169.5), vec2(-100., 0.)),
                2 => (point(120., 139.), vec2(200., 0.)),
                3 => (point(47., 169.5), vec2(0., 48. * z)),
                _ => (point(24., 139.), egui::Vec2::ZERO),
            };
            let pos = origin + delta * (step as f32 / 3.).min(1.);
            raw.events.push(Event::PointerMoved(pos));
            if matches!(step, 0 | 3) {
                raw.events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: step == 0,
                    modifiers: Modifiers::NONE,
                });
            }
        } else if phase < 30 {
            if phase == 25 {
                ensure!(
                    self.undo.len() == 5 && rows[0]["active"] == true && rows[1]["active"] == true,
                    "整组开关不正确"
                );
            }
            self.history(false);
        } else {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "LoRA 拖动撤销失败"
            );
        }
        Ok(())
    }

    fn trigger_input(&mut self, raw: &mut RawInput, phase: usize) -> Result<()> {
        let targets = self.canvas.triggers.probe.context("未开启触发词回放")?;
        let at = |i: usize| targets[i].with_context(|| format!("触发词控件 {i} 不可见"));
        let first = &self.doc["nodes"][5]["widgets_values"][3][0];
        match phase {
            0 | 31 => ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "没有完整还原触发词"
            ),
            1 => raw.events.push(Event::PointerMoved(at(0)?)),
            2 => raw.events.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: vec2(0., 1.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            }),
            4 | 5 | 12 | 13 => {
                let pos = at(if phase < 10 { 1 } else { 2 })?;
                raw.events.push(Event::PointerMoved(pos));
                raw.events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: phase == 4 || phase == 12,
                    modifiers: Modifiers::NONE,
                });
            }
            22 => {
                ensure!(
                    first["strength"] == 1.02
                        && first["items"][1]["active"] == false
                        && first["active"] == true
                        && self.undo.len() == 2,
                    "未按预期调节强度和单个成员"
                );
                self.history(false);
            }
            26 => {
                ensure!(
                    first["strength"] == 1.02 && first["items"][1]["active"] == true,
                    "撤销误改触发词强度"
                );
                self.history(false);
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn instance_example() -> Result<Self> {
        Ok(Self::replay(
            parse(include_str!("../../examples/instances.json"))?,
            Scene::Instances,
        ))
    }
    /// 合成服务消息让诊断模式可离线回放，不引入每帧联网或真实排队。
    pub(crate) fn failure_example() -> Result<Self> {
        let mut app = Self::replay(
            parse(include_str!("../../examples/instances.json"))?,
            Scene::Failures,
        );
        let errors = json!({"node_errors":{
            "10:7":{"class_type":"ImageInvert","dependent_outputs":["10:6"],"errors":[{"message":"Required input is missing","details":"image","extra_info":{"input_name":"image"}}]},
            "11:8":{"class_type":"ImageFlip","errors":[{"message":"Required input is missing","details":"image","extra_info":{"input_name":"image"}}]},
            "1":{"class_type":"EmptyImage","errors":[{"message":"Value smaller than min of 1","details":"width","extra_info":{"input_name":"width"}}]}
        }});
        app.receive_issues(0, crate::issues::Issue::response(&errors));
        Ok(app)
    }

    pub(super) fn failure_hits(&mut self, hits: [Option<Pos2>; 3]) {
        if let Some(replay) = self.relink_probe.as_mut()
            && replay.scene == Scene::Failures
        {
            for (at, hit) in replay.hits.iter_mut().zip(hits) {
                if hit.is_some() {
                    *at = hit;
                }
            }
        }
    }

    pub(super) fn instance_hit(&mut self, key: &str, pos: Pos2) {
        if let Some(replay) = self.relink_probe.as_mut()
            && replay.scene == Scene::Instances
        {
            let index = match key {
                "" => 0,
                "10" => 1,
                "11" => 2,
                _ => return,
            };
            replay.hits[index] = Some(pos);
        }
    }

    /// 每轮两次打开菜单，依次进入共享实例，再发送 Esc。所有事件只注入
    /// 内置示例窗口。逐帧检查执行前缀，单查子图下标不能区分这两个实例。
    fn instance_input(
        &self,
        raw: &mut RawInput,
        phase: usize,
        hits: [Option<Pos2>; 3],
    ) -> Result<()> {
        if matches!(phase, 0 | 31) {
            ensure!(
                self.doc == self.saved
                    && self.undo.is_empty()
                    && self.sub.is_none()
                    && self.parents.is_empty(),
                "未恢复主图"
            );
        }
        if matches!(phase, 8 | 18) {
            let expected = if phase == 8 { "10:" } else { "11:" };
            if self
                .relink_probe
                .is_some_and(|r| r.scene == Scene::Failures)
            {
                let id = if phase == 8 { 7 } else { 8 };
                let [idx] = self.canvas.selected.as_slice() else {
                    anyhow::bail!("未选中错误节点 · {}", self.status)
                };
                ensure!(
                    self.g()["nodes"][*idx]["id"] == id
                        && self.inspector
                        && self.geometry.as_ref().is_some_and(|g| g
                            .failures
                            .get(idx)
                            .is_some_and(|fields| fields.contains("image"))),
                    "错误定位或输入标记不匹配 · {}",
                    self.status
                );
            }
            ensure!(
                self.canvas.prefix.as_deref() == Some(expected) && self.parents.len() == 1,
                "子图菜单未定位 {expected} · {}",
                self.status
            );
        }
        if phase < 20 {
            let k = phase % 10;
            if matches!(k, 0 | 1 | 5 | 6) {
                let idx = if k < 2 { 0 } else { 1 + phase / 10 };
                let pos = hits[idx].context("未绘制实例菜单项")?;
                raw.events.push(Event::PointerMoved(pos));
                raw.events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: matches!(k, 0 | 5),
                    modifiers: Modifiers::NONE,
                });
            }
        } else if matches!(phase, 21 | 22) {
            raw.events.push(Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: phase == 21,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        }
        Ok(())
    }

    pub(crate) fn clipboard_example() -> Result<Self> {
        // 首帧前检查两种格式都可处理固定示例，后续每轮走实际 Paste 事件。
        crate::clipboard::replay_data()?;
        Ok(Self::replay(super::empty_workflow(), Scene::Clipboard))
    }

    /// 交替覆盖纯框和混合选区的 HTML 粘贴、偏移复制和只删除副本。
    /// 按键走窗口事件，避免通过 Ctrl+C 或 Ctrl+X 改写用户剪贴板。
    fn group_clipboard_input(
        &mut self,
        raw: &mut RawInput,
        phase: usize,
        mixed: bool,
    ) -> Result<()> {
        let groups = list(&self.doc["groups"]);
        if mixed && matches!(phase, 2 | 5 | 8 | 11 | 14 | 22) {
            let nodes = list(&self.doc["nodes"]);
            ensure!(nodes.len() == groups.len(), "粘贴或删除时选区丢失");
            for (node, group) in nodes.iter().zip(groups) {
                let xy = pair(&group["bounding"]);
                let offset = egui::Pos2::from(pair(&node["pos"])) - egui::Pos2::from(xy);
                ensure!(
                    (offset - vec2(50., 70.)).length() < 0.01,
                    "混合粘贴偏移错误"
                );
            }
        }
        match phase {
            0 | 19 | 26 | 31 => ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "分组撤销后文档未还原"
            ),
            2 => ensure!(
                self.canvas.selected_groups() == &BTreeSet::from([0])
                    && groups.len() == 1
                    && (!mixed || self.canvas.selected == [0]),
                "分组粘贴失败 · {}",
                self.status
            ),
            5 | 11 => {
                ensure!(
                    groups.len() == 2 && self.undo.len() == 2,
                    "复制或恢复分组失败"
                );
                let [x, y] = pair(&groups[0]["bounding"]);
                ensure!(
                    pair(&groups[1]["bounding"]) == [x + 32., y + 32.]
                        && groups[1]["id"] != groups[0]["id"],
                    "副本位置或编号错误"
                );
                if phase == 5 {
                    ensure!(
                        self.canvas.selected_groups() == &BTreeSet::from([1])
                            && (!mixed || self.canvas.selected == [1]),
                        "新副本未选中"
                    );
                }
            }
            8 | 14 | 22 => ensure!(groups.len() == 1 && groups[0]["id"] == 1, "分组历史错误"),
            _ => {}
        }
        if phase == 0 {
            raw.events.push(Event::PointerMoved(pos2(480., 330.)));
            raw.events
                .push(Event::Paste(crate::clipboard::replay_group_data(mixed)?));
        }
        let (key, pressed) = match phase {
            3 | 4 => (Key::D, phase == 3),
            6 | 7 => (Key::Delete, phase == 6),
            9 | 10 | 12 | 13 | 15 | 16 | 24 | 25 => (Key::Z, phase.is_multiple_of(3)),
            20 | 21 => (Key::Y, phase == 20),
            _ => return Ok(()),
        };
        let modifiers = if pressed && key != Key::Delete {
            Modifiers::COMMAND
        } else {
            Modifiers::NONE
        };
        raw.events.push(Event::ModifiersChanged(modifiers));
        raw.events.push(Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        });
        Ok(())
    }

    /// 粘贴含有 1 个定义的 5 节点选区，再执行撤销、重做和撤销。
    /// 每轮检查主图和子图的连线与分线点，防止只恢复可见的实例外壳。
    fn clipboard_input(&mut self, raw: &mut RawInput, phase: usize) -> Result<()> {
        if matches!(phase, 0 | 10 | 26 | 31) {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "粘贴撤销后工作流未还原"
            );
        }
        if phase == 0 {
            self.canvas.fit = true;
            raw.events
                .push(Event::Paste(crate::clipboard::replay_data()?));
        }
        if matches!(phase, 2 | 18) {
            ensure!(
                subgraphs(&self.doc).len() == 1
                    && self.undo.len() == 1
                    && list(&self.doc["nodes"]).len() == 5,
                "粘贴后实例或历史丢失 · {}",
                self.status
            );
            for g in [&self.doc, &subgraphs(&self.doc)[0]] {
                verify_links(g)?;
                ensure!(
                    crate::routes::Routes::read(g)?.points.len() == 3,
                    "粘贴后路径丢失"
                );
            }
        }
        // 在首次粘贴与历史回放之间，单独复制预览节点并带回已有的上游。
        // 同帧松开修饰键可检测按键快照是否丢失。全程不访问系统剪贴板。
        if phase == 3 {
            let i = list(&self.doc["nodes"])
                .iter()
                .position(|n| n["type"] == "PreviewImage")
                .context("缺少预览节点")?;
            let data = crate::clipboard::selection(&self.doc, None, &[i])?;
            raw.events.push(crate::clipboard::connected_key());
            raw.events.push(Event::Paste(data.to_string()));
            raw.events.push(Event::ModifiersChanged(Modifiers::NONE));
        }
        if phase == 4 {
            raw.events.push(Event::Key {
                key: Key::V,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        }
        if phase == 5 {
            verify_links(&self.doc)?;
            let nodes = list(&self.doc["nodes"]);
            let links = list(&self.doc["links"]);
            ensure!(
                self.undo.len() == 2
                    && nodes.len() == 6
                    && links.len() == 5
                    && nodes[5]["inputs"][0]["link"] == *slot(&links[4], 0)
                    && slot(&links[4], 1) == slot(&links[3], 1),
                "粘贴的预览未重连 · {}",
                self.status
            );
        }
        if matches!(phase, 6 | 7) {
            Self::history_key(raw, phase + 2);
        }
        if phase >= 8 {
            Self::history_key(raw, phase);
        }
        Ok(())
    }

    pub(crate) fn unpack_example() -> Result<Self> {
        Ok(Self::replay(
            parse(include_str!("../../examples/floating-instance.json"))?,
            Scene::Unpack,
        ))
    }

    pub(crate) fn fanout_example() -> Result<Self> {
        Ok(Self::replay(
            parse(include_str!("../../examples/floating-fanout.json"))?,
            Scene::Fanout,
        ))
    }

    /// 每轮四组按下与释放，组间留出稳定帧。直接选中合成实例，展开和历史
    /// 必须由窗口快捷键驱动。每次恢复都核对完整文档，不能只查节点数。
    fn unpack_input(&mut self, raw: &mut RawInput, phase: usize, fanout: bool) -> Result<()> {
        if matches!(phase, 0 | 10 | 26 | 31) {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "展开撤销后工作流未还原"
            );
        }
        if phase == 0 {
            self.canvas.points.clear();
            self.canvas.selected = vec![4];
        }
        if matches!(phase, 2 | 18) {
            verify_links(self.g())?;
            let r = crate::routes::Routes::read(self.g())?;
            let owner = &self.doc["nodes"][5];
            ensure!(
                subgraphs(&self.doc).is_empty()
                    && self.undo.len() == 1
                    && owner["type"] == "ImageCompositeMasked"
                    && r.floating.len() == 2
                    && r.points.len() == 8
                    && r.floating.iter().all(|f| f.owner() == &owner["id"])
                    && if fanout {
                        let (a, b) = (&r.floating[0], &r.floating[1]);
                        a.link["target_slot"] == 0
                            && b.link["target_slot"] == 1
                            && a.path.len() == 4
                            && b.path.len() == 4
                            && a.path.iter().all(|id| !b.path.contains(id))
                    } else {
                        r.floating
                            .iter()
                            .all(|f| f.path.len() == if f.out() { 2 } else { 3 })
                    },
                "展开或重做时线头丢失 · {}",
                self.status
            );
        }
        Self::history_key(raw, phase);
        Ok(())
    }

    fn history_key(raw: &mut RawInput, phase: usize) {
        let key = match phase / 8 {
            0 => Key::G,
            2 => Key::Y,
            _ => Key::Z,
        };
        let pressed = phase.is_multiple_of(8);
        let mods = if !pressed {
            Modifiers::NONE
        } else if key == Key::G {
            Modifiers::COMMAND | Modifiers::ALT
        } else {
            Modifiers::COMMAND
        };
        if phase % 8 < 2 {
            raw.events.push(Event::ModifiersChanged(mods));
            raw.events.push(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: mods,
            });
        }
    }

    /// 每八轮覆盖对齐、移动吸附、四角缩放以及节点和分组的内容尺寸。显式对齐应移动固定节点，
    /// Shift 拖动则要保留它的原位置。缩放使用有上下游连线的遮罩合成节点。
    pub(crate) fn layout_example() -> Result<Self> {
        let mut doc = parse(crate::SAMPLE)?;
        doc["nodes"][1]["flags"]["pinned"] = json!(true);
        // 第一、二个节点在框内，第三个在框下方。留出足够余量使贴合动作可见。
        doc["groups"] = json!([
            {"id":1,"title":"输入","bounding":[-25,-80,290,484],"flags":{}},
            {"id":2,"title":"子组","bounding":[-3,-36,238,186],"flags":{}}
        ]);
        Ok(Self::replay(doc, Scene::Layout))
    }

    pub(crate) fn badge_example() -> Result<Self> {
        Ok(Self::replay(
            parse(include_str!("../../examples/link-badges.json"))?,
            Scene::BadgeReveal,
        ))
    }

    /// 依次进入三条线的输出、输入标签和空白区。下一帧读取实际提交绘制的
    /// 边序号和线段数，确认覆盖公共根点、两个独立下游和无分线的直接连接。
    fn badge_input(&self, raw: &mut RawInput, phase: usize) -> Result<()> {
        raw.focused = true;
        let targets = [
            (pos2(252., 15.), Some((1, 3, 2))),
            (pos2(590., 155.), Some((1, 3, 2))),
            (pos2(255., 37.), Some((5, 3, 2))),
            (pos2(590., -142.), Some((5, 3, 2))),
            (pos2(255., 232.), Some((2, 1, 0))),
            (pos2(590., 177.), Some((2, 1, 0))),
            (pos2(460., -30.), None),
            (pos2(370., 255.), None),
        ];
        let (at, expected) = targets[phase / 4];
        if phase % 4 == 3 {
            ensure!(
                self.canvas.revealed == expected,
                "标签悬停不符，第 {phase} 帧，期望 {expected:?}，实际 {:?}",
                self.canvas.revealed
            );
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "悬停修改了原图"
            );
        }
        raw.events.push(Event::PointerMoved(
            at * self.canvas.zoom + self.canvas.offset,
        ));
        Ok(())
    }

    pub(crate) fn marquee_example() -> Result<Self> {
        Ok(Self::replay(
            parse(include_str!("../../examples/stacked-reroutes.json"))?,
            Scene::Marquee,
        ))
    }

    /// 只在独立隐藏窗口合成焦点和指针事件。框住同源两支的公共线段，
    /// 交替隐藏和断开，给工具条、标签、悬空线重绘和撤销各保留数帧。
    fn marquee_input(&mut self, raw: &mut RawInput, phase: usize, hide: bool) -> Result<()> {
        raw.focused = true;
        if phase == 0 || phase == 12 || phase == 28 {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "框选撤销未还原文档"
            );
        }
        if phase <= 3 {
            let at = pos2(260., 1.).lerp(pos2(288., 99.), phase as f32 / 3.) * self.canvas.zoom
                + self.canvas.offset;
            let mods = Modifiers::COMMAND;
            raw.events.push(Event::ModifiersChanged(mods));
            raw.events.push(Event::PointerMoved(at));
            if phase == 0 || phase == 3 {
                raw.events.push(Event::PointerButton {
                    pos: at,
                    pressed: phase == 0,
                    button: PointerButton::Primary,
                    modifiers: mods,
                });
            }
        }
        if phase == 4 {
            raw.events.push(Event::ModifiersChanged(Modifiers::NONE));
            let picked = self.canvas.wires.as_ref().context("公共段未选中")?;
            ensure!(
                picked
                    .edges
                    .iter()
                    .map(|l| slot(l, 0).as_u64())
                    .eq([Some(2), Some(6)]),
                "选中了额外支路"
            );
        }
        if phase == 7 {
            self.action(if hide {
                Action::HideWires
            } else {
                Action::DeleteWires
            })?;
        }
        if phase == 8 || phase == 20 {
            ensure!(
                self.undo.len() == 1 && self.canvas.wires.is_none(),
                "框选操作没有独立历史"
            );
            verify_links(self.g())?;
            if hide {
                ensure!(
                    self.doc["links"] == self.saved["links"]
                        && self.doc["extra"]["linkPresentation"]
                            == json!({"2":{"hidden":true},"6":{"hidden":true}}),
                    "隐藏范围错误"
                );
            } else {
                ensure!(
                    list(&self.doc["links"])
                        .iter()
                        .map(|l| slot(l, 0).as_u64())
                        .eq([Some(1), Some(3), Some(4), Some(5)]),
                    "断线范围错误"
                );
            }
        }
        if phase >= 8 {
            Self::history_key(raw, phase);
        }
        Ok(())
    }

    /// 让窗口完整和局部重绘路径都收到真实按下、拖动、松开与历史事件。
    /// 四角向外拖，最后吸附。向西、向北的变化还会移动节点原点。
    fn node_size_input(&mut self, raw: &mut RawInput, phase: usize, corner: usize) -> Result<()> {
        let west = corner.is_multiple_of(2);
        let north = corner < 2;
        if phase == 0 {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "缩放初始状态不符"
            );
            self.canvas.selected = vec![4];
        }
        if phase <= 5 {
            let mods = if (2..=4).contains(&phase) {
                Modifiers::SHIFT
            } else {
                Modifiers::NONE
            };
            raw.events.push(Event::ModifiersChanged(mods));
            let start = pos2(
                if west { 624. } else { 862. },
                if north { 114. } else { 303. },
            );
            let delta = vec2(
                if west { -23. } else { 23. },
                if north { -24. } else { 24. },
            );
            let pos = (start + delta * (phase.min(3) as f32 / 3.)) * self.canvas.zoom
                + self.canvas.offset;
            raw.events.push(Event::PointerMoved(pos));
            if phase == 0 || phase == 4 {
                raw.events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: phase == 0,
                    modifiers: mods,
                });
            }
        }
        if matches!(phase, 7 | 18) {
            let n = &self.g()["nodes"][4];
            let origin = [
                if west { 600. } else { 620. },
                if north { 120. } else { 140. },
            ];
            ensure!(
                pair(&n["pos"]) == origin
                    && pair(&n["size"]) == [270., 190.]
                    && self.undo.len() == 1
                    && self.serial == 0,
                "角 {corner} 缩放或重做不符"
            );
            verify_links(self.g())?;
        }
        if matches!(phase, 10 | 31) {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "缩放撤销后仍有改动"
            );
        }
        if phase >= 8 {
            Self::history_key(raw, phase);
        }
        Ok(())
    }

    /// 沿用菜单的动作和真正的撤销按键。两次恢复后核对整图，防止端口、
    /// 相邻组、固定状态或隐藏控件在缩放中被改写。
    fn fit_input(&mut self, raw: &mut RawInput, phase: usize, group: bool) -> Result<()> {
        if phase == 0 {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "适应内容的初始状态错误"
            );
            if group {
                self.canvas.selected.clear();
                self.action(Action::FitGroup(0, Default::default()))?;
            } else {
                self.canvas.selected = vec![0, 1];
                self.action(Action::FitNodes)?;
            }
        }
        if matches!(phase, 7 | 18) {
            let mut expected = self.saved.clone();
            if group {
                // 子框比节点左侧多 3、顶部多 6、右侧多 5，底部仍由第二个节点决定。
                expected["groups"][0]["bounding"] = json!([-13., -76., 258., 445.]);
            } else {
                for i in [0, 1] {
                    expected["nodes"][i]["size"] = json!([210., 130.]);
                }
            }
            ensure!(
                self.doc == expected && self.undo.len() == 1 && self.serial == 0,
                "适应内容不符，分组={group}"
            );
            verify_links(self.g())?;
        }
        if matches!(phase, 10 | 31) {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "适应内容撤销后仍有改动"
            );
        }
        if phase >= 8 {
            Self::history_key(raw, phase);
        }
        Ok(())
    }

    /// 从标题起拖。中途按 Ctrl 时只有外框移动，松手时 Shift 应分别吸附
    /// 每层边框和可移动节点。使用真实事件，避免直接调用布局函数漏掉选区错误。
    fn group_motion_input(&mut self, raw: &mut RawInput, phase: usize, pause: bool) -> Result<()> {
        if phase == 0 {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "分组移动初始状态错误"
            );
            self.canvas.selected.clear();
            self.canvas.clear_group();
        }
        if phase <= 5 {
            let mods = match phase {
                2 if pause => Modifiers::COMMAND | Modifiers::CTRL,
                4 => Modifiers::SHIFT,
                _ => Modifiers::NONE,
            };
            let at = pos2(90., -65.) + vec2(12., 8.) * phase.min(3) as f32;
            let pos = at * self.canvas.zoom + self.canvas.offset;
            raw.events.push(Event::ModifiersChanged(mods));
            raw.events.push(Event::PointerMoved(pos));
            if phase == 0 || phase == 4 {
                raw.events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: phase == 0,
                    modifiers: mods,
                });
            }
        }
        if phase == 7 {
            ensure!(
                self.canvas.group_selection() == Some(0),
                "分组移动后选区错误"
            );
        }
        if matches!(phase, 7 | 18) {
            let mut expected = self.saved.clone();
            let (x, y) = if pause { (20., -20.) } else { (30., -10.) };
            expected["groups"][0]["bounding"] = json!([10., -60., 290, 484]);
            expected["groups"][1]["bounding"] = json!([x, y, 238, 186]);
            expected["nodes"][0]["pos"] = json!([if pause { 20. } else { 40. }, 20.]);
            ensure!(
                self.doc == expected && self.undo.len() == 1 && self.serial == 0,
                "分组移动不符 ctrl={pause} groups={} node={}",
                self.doc["groups"],
                self.doc["nodes"][0]["pos"]
            );
            verify_links(self.g())?;
        }
        if matches!(phase, 10 | 31) {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "分组移动撤销后仍有改动"
            );
        }
        if phase >= 8 {
            Self::history_key(raw, phase);
        }
        Ok(())
    }

    fn layout_input(&mut self, raw: &mut RawInput, phase: usize, align: bool) -> Result<()> {
        if phase == 0 {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "排列初始状态错误"
            );
            self.canvas.selected = vec![1, 0, 3];
            if align {
                self.action(Action::Place(crate::layout::Placement::Right, Some(3)))?;
            }
        }
        if !align && phase <= 5 {
            let mods = if (2..=4).contains(&phase) {
                Modifiers::SHIFT
            } else {
                Modifiers::NONE
            };
            raw.events.push(Event::ModifiersChanged(mods));
            let start = pos2(90., -14.);
            let delta = vec2(-23., 43.) * (phase.min(3) as f32 / 3.);
            let pos = (start + delta) * self.canvas.zoom + self.canvas.offset;
            raw.events.push(Event::PointerMoved(pos));
            if phase == 0 || phase == 4 {
                raw.events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: phase == 0,
                    modifiers: mods,
                });
            }
        }
        if matches!(phase, 7 | 18) {
            let nodes = list(&self.g()["nodes"]);
            let expected = if align {
                [[317., 0.], [317., 217.], [312., 405.]]
            } else {
                [[-20., 40.], [0., 217.], [290., 450.]]
            };
            let actual = [0, 1, 3].map(|i: usize| pair(&nodes[i]["pos"]));
            ensure!(
                actual == expected
                    && self.undo.len() == 1
                    && self.serial == 0
                    && self.canvas.selected == [1, 0, 3],
                "节点排列或吸附不符 {actual:?}"
            );
            verify_links(self.g())?;
        }
        if matches!(phase, 10 | 31) {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "排列撤销后仍有改动"
            );
        }
        if phase >= 8 {
            Self::history_key(raw, phase);
        }
        Ok(())
    }

    pub(crate) fn relink_example() -> Result<Self> {
        let mut doc = parse(crate::SAMPLE)?;
        connect(&mut doc, (0, 0), (5, 0))?;
        Ok(Self::replay(doc, Scene::Relink))
    }

    /// 固定的双向悬空线样本。与普通改线共用输入屏蔽、窗口、撤销和计量流程。
    pub(crate) fn floating_example() -> Result<Self> {
        let doc = parse(include_str!("../../examples/floating.json"))?;
        Ok(Self::replay(doc, Scene::Floating))
    }

    /// 交替更换公共上游和从单个分支接出新线，使用与事件测试相同的固定样本。
    pub(crate) fn reroute_example() -> Result<Self> {
        let doc = parse(include_str!("../../examples/reroute-branches.json"))?;
        Ok(Self::replay(doc, Scene::Reroute))
    }

    /// 两个悬空输出、一个悬空输入与一条正常连线共用屏幕位置，文档 ID 互异。
    pub(crate) fn stacked_example() -> Result<Self> {
        let doc = parse(include_str!("../../examples/stacked-reroutes.json"))?;
        Ok(Self::replay(doc, Scene::Stacked))
    }

    /// 与正常窗口相同的连线和撤销路径。启用类型文字以覆盖胶囊宽度变化。
    pub(crate) fn legacy_route_example() -> Result<Self> {
        let mut doc = parse(include_str!("../../examples/reroutes.json"))?;
        doc["nodes"][6] = legacy::toggle(&doc, 6)?;
        Ok(Self::replay(doc, Scene::Legacy))
    }

    /// 在内置渐变图上双击输入、点独立参数的右箭头、撤销与重做。固定相机
    /// 使左侧新节点完整可见，在两个目标之间交替，避免复用上轮点击状态。
    pub(crate) fn primitive_example() -> Result<Self> {
        Ok(Self::replay(parse(crate::SAMPLE)?, Scene::Primitive))
    }
    fn primitive_input(&mut self, raw: &mut RawInput, phase: usize, target: usize) -> Result<()> {
        raw.focused = true;
        // 隐藏窗口会连续提交，按固定逻辑时钟模拟双击间隔，和机器帧率解耦。
        raw.time = Some(100. + self.relink_probe.unwrap().frame as f64 / 30.);
        if phase == 0 {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "参数回放初始状态错误"
            );
            self.canvas.zoom = 1.;
            self.canvas.offset = vec2(311., 162.);
            self.canvas.fit = false;
        }
        if matches!(phase, 1..=4 | 7 | 8) {
            let at = if phase <= 4 {
                crate::canvas::Geometry::new(self.g(), &self.catalog, &[])
                    .socket_position(target, false, 0)
                    .context("未找到宽度输入")?
            } else {
                let n = &self.g()["nodes"][6];
                ensure!(
                    n["type"] == crate::primitive::CLASS && n["widgets_values"][0] == 768,
                    "双击未提取宽度"
                );
                let [x, y] = pair(&n["pos"]);
                pos2(x + 186., y + 37.)
            };
            let pos = at * self.canvas.zoom + self.canvas.offset;
            raw.events.push(Event::PointerMoved(pos));
            raw.events.push(Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: matches!(phase, 1 | 3 | 7),
                modifiers: Modifiers::NONE,
            });
        }
        match phase {
            11 | 22 => {
                let nodes = &self.g()["nodes"];
                ensure!(
                    nodes[6]["widgets_values"][0] == 769
                        && nodes[target]["widgets_values"][0] == 769
                        && self.undo.len() == 2
                        && self.serial == 0,
                    "步进未传给下游"
                );
                verify_links(self.g())?;
            }
            13 | 24 | 26 => self.history(false),
            16 => {
                ensure!(
                    self.g()["nodes"][target]["widgets_values"][0] == 768,
                    "参数撤销失败"
                );
                self.history(true);
            }
            29 => ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "提取撤销失败"
            ),
            _ => {}
        }
        Ok(())
    }
    pub(crate) fn relink_input(&mut self, raw: &mut RawInput) -> Result<()> {
        let Some(Replay { frame, scene, hits }) = self.relink_probe else {
            return Ok(());
        };
        self.relink_probe = Some(Replay {
            frame: frame + 1,
            scene,
            hits,
        });
        let Some(step) = frame.checked_sub(WARMUP) else {
            return Ok(());
        };
        let phase = step % CYCLE;
        if scene == Scene::LoraList {
            // 隐藏窗口没有系统焦点。只给内置回放提供模拟焦点，不抢占桌面，
            // 否则每次刚开始拖动就会被正常的失焦保护取消。
            raw.focused = true;
            return self.lora_list_input(raw, phase);
        }
        if scene == Scene::Triggers {
            return self.trigger_input(raw, phase);
        }
        if matches!(scene, Scene::Instances | Scene::Failures) {
            return self.instance_input(raw, phase, hits);
        }
        if scene == Scene::Folders {
            raw.focused = true;
            raw.time = Some(100. + frame as f64 / 30.);
            raw.events.clear();
            ensure!(
                self.doc == self.saved && self.undo.is_empty() && self.reconnect.is_some(),
                "文件夹回放污染工作流或连接"
            );
            if let Some(pos) = self
                .node_library
                .folder_step(phase, !(step / CYCLE).is_multiple_of(2))?
            {
                raw.events.extend([
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: phase.is_multiple_of(2),
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
            return Ok(());
        }
        if scene == Scene::BatchGrid {
            return self.batch_grid_input(raw, phase);
        }
        if scene == Scene::Shelf {
            return self.shelf_input(raw, phase);
        }
        if scene == Scene::Hand {
            return self.hand_probe_input(raw, phase);
        }
        if matches!(scene, Scene::Pinch | Scene::Resize) {
            return self.pinch_input(raw, phase);
        }
        if scene == Scene::Primitive {
            return self.primitive_input(raw, phase, (step / CYCLE) % 2);
        }
        if scene == Scene::BadgeReveal {
            return self.badge_input(raw, phase);
        }
        if scene == Scene::Marquee {
            return self.marquee_input(raw, phase, (step / CYCLE).is_multiple_of(2));
        }
        if scene == Scene::Layout {
            let mode = (step / CYCLE) % LAYOUT_MODES;
            return match mode {
                0 | 1 => self.layout_input(raw, phase, mode == 0),
                2..=5 => self.node_size_input(raw, phase, mode - 2),
                6 | 7 => self.fit_input(raw, phase, mode == 7),
                _ => self.group_motion_input(raw, phase, mode == 9),
            };
        }
        if scene == Scene::Clipboard {
            if !(step / CYCLE).is_multiple_of(2) {
                return self.group_clipboard_input(raw, phase, (step / CYCLE) % 4 == 3);
            }
            return self.clipboard_input(raw, phase);
        }
        if matches!(scene, Scene::Unpack | Scene::Fanout) {
            return self.unpack_input(raw, phase, scene == Scene::Fanout);
        }
        let all = (step / CYCLE).is_multiple_of(2);
        // 一轮从第一个色块 Shift 拖到第二个色块，下一轮拖到已占用的合成节点。
        // 末端停留若干帧，让端口名、替换提示和局部重绘都进入采样。
        if phase == 0 {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "撤销后工作流未还原"
            );
        }
        let loose = scene == Scene::Floating;
        let fork = scene == Scene::Reroute;
        let stacked = scene == Scene::Stacked;
        // 手柄先接悬空线。从节点拖回同一圆心则命中文档中排在前面的普通点。
        let drop_center = stacked && (step / CYCLE) % 4 >= 2;
        // 前两轮从手柄出发，另两轮从端口出发。样本的预览输入已占用，
        // Ctrl+Alt+Shift 保留输入端、重选来源。仅按 Alt 会立即复制节点。
        // 两种方向都必须生成相同的分支。
        let reverse = fork && (step / CYCLE) % 4 >= 2;
        let mods = if reverse && !all && phase <= 27 {
            Modifiers::ALT | Modifiers::SHIFT | Modifiers::CTRL | Modifiers::COMMAND
        } else if phase <= 27 && all && scene == Scene::Relink {
            Modifiers::SHIFT
        } else if phase == 29 {
            Modifiers::COMMAND
        } else {
            Modifiers::NONE
        };
        raw.events.push(Event::ModifiersChanged(mods));
        if phase <= 27 {
            let handle = crate::route_view::SLOT_OFFSET;
            let (src, dst) = if stacked {
                let node = if all {
                    pos2(222., 232.)
                } else {
                    pos2(948., -142.)
                };
                let center = pos2(484., 120.);
                if drop_center {
                    (node, center)
                } else {
                    (center + vec2(if all { -handle } else { handle }, 0.), node)
                }
            } else if scene == Scene::Legacy {
                (pos2(222., if all { 449. } else { 15. }), pos2(440., 259.))
            } else if reverse && all {
                (pos2(222., 232.), pos2(325., 110.))
            } else if reverse {
                (pos2(948., -142.), pos2(484., 120.))
            } else if fork && all {
                (pos2(325. - handle, 110.), pos2(222., 232.))
            } else if fork {
                (pos2(484. + handle, 120.), pos2(948., -142.))
            } else if loose && all {
                (pos2(440. + handle, 24.), pos2(628., 155.))
            } else if loose {
                (pos2(425. - handle, 250.), pos2(222., 232.))
            } else if all {
                (pos2(222., 15.), pos2(72., 203.))
            } else {
                (pos2(222., 232.), pos2(692., 126.))
            };
            // 分线点先悬停一帧，让手柄出现，再按下隐藏。全帧与增量对照
            // 同时覆盖两个方向的提示出现和消失，不能只回放拖动后的状态。
            let press = usize::from(loose || fork || stacked);
            let t = phase.saturating_sub(press) as f32 / (22 - press) as f32;
            let pos = src.lerp(dst, t.min(1.)) * self.canvas.zoom + self.canvas.offset;
            raw.events.push(Event::PointerMoved(pos));
            if phase == press || phase == 27 {
                raw.events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: phase == press,
                    modifiers: mods,
                });
            }
        }
        if phase == 28 {
            verify_links(self.g())?;
            if scene == Scene::Legacy {
                let route = &self.g()["nodes"][6];
                let expected = if all { "MASK" } else { "IMAGE" };
                ensure!(
                    self.undo.len() == 1
                        && route["outputs"][0]["type"] == expected
                        && route["outputs"][0]["name"] == expected
                        && route["inputs"][0]["link"] == 8
                        && pair(&route["size"]) == [if all { 75. } else { 82. }, 26.]
                        && self.g()["nodes"][4]["inputs"][1]["link"].is_null() == all,
                    "旧版分线节点换源结果不符 · {}",
                    self.status
                );
            } else if stacked {
                let routes = crate::routes::Routes::read(self.g())?;
                let (path, from, to) = match (drop_center, all) {
                    (true, true) => (vec![2], 2, 5),
                    (true, false) => (vec![1, 2], 1, 8),
                    (false, true) => (vec![6], 2, 9),
                    (false, false) => (vec![4], 1, 8),
                };
                let last = list(&self.g()["links"]).last().context("缺少目标连线")?;
                ensure!(
                    self.undo.len() == 1
                        && routes.paths.last() == Some(&path)
                        && last[1] == from
                        && last[3] == to
                        && routes.floating.len() == if drop_center { 3 } else { 2 },
                    "重叠分线接错了目标 · {}",
                    self.status
                );
            } else if fork {
                let paths = crate::routes::Routes::read(self.g())?;
                let links = list(&self.doc["links"]);
                let last = links.last().context("样本没有连线")?;
                ensure!(
                    links.len() == 7
                        && self.undo.len() == 1
                        && if all {
                            links[5] == json!([8, 2, 0, 5, 0, "IMAGE"])
                                && last == &json!([9, 2, 0, 7, 0, "IMAGE"])
                                && paths.paths[5..] == [vec![1, 2], vec![1, 3]]
                        } else {
                            last == &json!([8, 1, 0, 8, 0, "IMAGE"]) && paths.paths[6] == [1, 2]
                        },
                    "分线手柄接线错误 · {}",
                    self.status
                );
            } else if loose {
                let paths = crate::routes::Routes::read(self.g())?;
                ensure!(
                    paths.floating.len() == 1
                        && self.undo.len() == 1
                        && paths.paths.last() == Some(&if all { vec![1, 2] } else { vec![3] }),
                    "悬空线头未按原路径接通"
                );
            } else {
                let expected = if all { json!([3, 7, 8]) } else { json!([3, 7]) };
                ensure!(
                    self.doc["nodes"][1]["outputs"][0]["links"] == expected && self.undo.len() == 1,
                    "拖线没有生效 · {}",
                    self.status
                );
            }
        }
        if matches!(phase, 29 | 30) {
            raw.events.push(Event::Key {
                key: Key::Z,
                physical_key: None,
                pressed: phase == 29,
                repeat: false,
                modifiers: mods,
            });
        }
        if phase == 31 {
            ensure!(
                self.doc == self.saved && self.undo.is_empty(),
                "改线撤销失败"
            );
        }
        Ok(())
    }
    pub(crate) fn verify_relink_probe(&self) -> Result<()> {
        let replay = self.relink_probe.context("尚未启用画布输入回放")?;
        let cycles = replay.frame.saturating_sub(WARMUP) / CYCLE;
        ensure!(cycles >= 2, "尚未完成两轮画布回放");
        if replay.scene == Scene::LoraList {
            println!(
                "lora_list_cycles={cycles} model=0.85 clip=0.40 scale=1.10 reorder=match all=true undo=match submitted=0"
            );
            return Ok(());
        }
        if replay.scene == Scene::Triggers {
            println!("trigger_cycles={cycles} wheel=1.02 child=off undo=match submitted=0");
            return Ok(());
        }
        if replay.scene == Scene::Failures {
            println!("failure_cycles={cycles} paths=10:7,11:8 input=image restored=1 submitted=0");
            return Ok(());
        }
        if replay.scene == Scene::Instances {
            println!("instance_cycles={cycles} paths=10,11 restored=1 submitted=0");
            return Ok(());
        }
        if replay.scene == Scene::Folders {
            println!("folder_cycles={cycles} icons=8 colors=6 save=match submitted=0");
            return Ok(());
        }
        if replay.scene == Scene::BatchGrid {
            println!(
                "batch_grid_cycles={cycles} count=12 last=match next=wrap keys=match back=match history=unchanged submitted=0"
            );
            return Ok(());
        }
        if replay.scene == Scene::Shelf {
            println!(
                "library_cycles={cycles} click=match drag=match cancel=match undo=match redo=match stars=match submitted=0"
            );
            return Ok(());
        }
        if replay.scene == Scene::Hand {
            ensure!(
                self.doc == self.saved && self.undo.is_empty() && self.redo.is_empty(),
                "手形工具改动了文档"
            );
            println!(
                "hand_cycles={cycles} pan=match zoom=match select=match unlock=match submitted=0"
            );
            return Ok(());
        }
        if matches!(replay.scene, Scene::Pinch | Scene::Resize) {
            ensure!(
                self.doc == self.saved && self.undo.is_empty() && self.redo.is_empty(),
                "双指手势改动了文档"
            );
            println!(
                "pinch_cycles={cycles} open=match header=protected tiny=match snap=match wheel=match submitted=0"
            );
            return Ok(());
        }
        if replay.scene == Scene::Primitive {
            println!(
                "primitive_cycles={cycles} double_click=match downstream=769 undo=match redo=match submitted=0"
            );
            return Ok(());
        }
        if replay.scene == Scene::BadgeReveal {
            println!(
                "badge_cycles={cycles} ends=6 blank=2 segments=match markers=match unchanged=true submitted=0"
            );
            return Ok(());
        }
        if replay.scene == Scene::Marquee {
            println!(
                "marquee_cycles={cycles} hide={} detach={} undo=match redo=match submitted=0",
                cycles.div_ceil(2),
                cycles / 2
            );
            return Ok(());
        }
        if replay.scene == Scene::Layout {
            let count =
                |mode: usize| cycles / LAYOUT_MODES + usize::from(cycles % LAYOUT_MODES > mode);
            let (align, snap, fit_nodes, fit_groups) = (count(0), count(1), count(6), count(7));
            let (drag, pause) = (count(8), count(9));
            ensure!(cycles >= LAYOUT_MODES, "尚未覆盖全部布局手势");
            println!(
                "layout_cycles={cycles} align={align} snap={snap} resize={} fit_nodes={fit_nodes} fit_groups={fit_groups} drag={drag} drag_ctrl={pause} undo=match redo=match submitted=0",
                cycles - align - snap - fit_nodes - fit_groups - drag - pause
            );
            return Ok(());
        }
        if replay.scene == Scene::Clipboard {
            println!(
                "clipboard_cycles={cycles} group_cycles={} mixed_cycles={} nodes=5 definitions=1 points=6 undo=match redo=match",
                cycles / 2,
                cycles / 4
            );
            return Ok(());
        }
        if replay.scene == Scene::Fanout {
            println!("fanout_cycles={cycles} targets=2 independent=8 undo=match redo=match");
            return Ok(());
        }
        if replay.scene == Scene::Unpack {
            println!("unpack_cycles={cycles} anchors=2 points=8 undo=match redo=match");
            return Ok(());
        }
        if replay.scene == Scene::Legacy {
            println!(
                "legacy_cycles={cycles} mask={} image={} undo=match submitted=0",
                cycles.div_ceil(2),
                cycles / 2
            );
            return Ok(());
        }
        if replay.scene == Scene::Stacked {
            ensure!(cycles >= 4, "重叠分线未覆盖两个拖动方向");
            println!(
                "stacked_cycles={cycles} tips=3 connected=1 directions=4 undo=match submitted=0"
            );
            return Ok(());
        }
        if replay.scene == Scene::Reroute {
            ensure!(cycles >= 4, "分线点回放未覆盖反向拖动");
            println!(
                "reroute_cycles={cycles} left={} right={} from_node={} undo=match",
                cycles.div_ceil(2),
                cycles / 2,
                cycles / 4 * 2 + (cycles % 4).saturating_sub(2)
            );
            return Ok(());
        }
        if replay.scene == Scene::Floating {
            println!(
                "floating_cycles={cycles} output={} input={} undo=match",
                cycles.div_ceil(2),
                cycles / 2
            );
            return Ok(());
        }
        println!(
            "relink_cycles={cycles} shift={} body={} undo=match",
            cycles.div_ceil(2),
            cycles / 2
        );
        Ok(())
    }
}
