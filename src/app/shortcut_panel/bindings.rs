//! 命令、原版 ID、默认键及持久化共用一份定义。工作流中的任意字段均不能改键。
use super::*;
use egui::Modifiers;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ActionId {
    Open,
    Save,
    Interrupt,
    Pack,
    Refresh,
    Group,
    Mute,
    Bypass,
    Pin,
    Collapse,
    Run,
    Front,
    ZoomIn,
    ZoomOut,
    Fit,
    Hand,
    Select,
    FitAll,
    Panel,
    Assets,
    Nodes,
    Models,
    Workflows,
    Minimap,
}

pub(super) struct Entry {
    pub action: ActionId,
    pub group: &'static str,
    pub label: &'static str,
    pub id: &'static str,
    pub defaults: &'static [Chord],
}

pub(super) const ENTRIES: &[Entry] = &[
    Entry {
        action: ActionId::Open,
        group: "工作流",
        label: "打开工作流",
        id: "Comfy.OpenWorkflow",
        defaults: &[Chord::new(Key::O, true, false, false)],
    },
    Entry {
        action: ActionId::Save,
        group: "工作流",
        label: "保存工作流",
        id: "Comfy.SaveWorkflow",
        defaults: &[Chord::new(Key::S, true, false, false)],
    },
    Entry {
        action: ActionId::Interrupt,
        group: "工作流",
        label: "中断本窗口任务",
        id: "Comfy.Interrupt",
        defaults: &[Chord::new(Key::Enter, true, true, false)],
    },
    Entry {
        action: ActionId::Pack,
        group: "工作流",
        label: "将选区转换为子图",
        id: "Comfy.Graph.ConvertToSubgraph",
        defaults: &[Chord::new(Key::E, true, false, true)],
    },
    Entry {
        action: ActionId::Refresh,
        group: "节点",
        label: "刷新节点定义",
        id: "Comfy.RefreshNodeDefinitions",
        defaults: &[Chord::new(Key::R, false, false, false)],
    },
    Entry {
        action: ActionId::Group,
        group: "节点",
        label: "将选中节点分组",
        id: "Comfy.Graph.GroupSelectedNodes",
        defaults: &[Chord::new(Key::G, true, false, false)],
    },
    Entry {
        action: ActionId::Mute,
        group: "节点",
        label: "禁用或恢复",
        id: "Comfy.Canvas.ToggleSelectedNodes.Mute",
        defaults: &[Chord::new(Key::M, true, false, false)],
    },
    Entry {
        action: ActionId::Bypass,
        group: "节点",
        label: "旁路或恢复",
        id: "Comfy.Canvas.ToggleSelectedNodes.Bypass",
        defaults: &[Chord::new(Key::B, true, false, false)],
    },
    Entry {
        action: ActionId::Pin,
        group: "节点",
        label: "固定或解除固定",
        id: "Comfy.Canvas.ToggleSelected.Pin",
        defaults: &[Chord::new(Key::P, false, false, false)],
    },
    Entry {
        action: ActionId::Collapse,
        group: "节点",
        label: "折叠或展开",
        id: "Comfy.Canvas.ToggleSelectedNodes.Collapse",
        defaults: &[Chord::new(Key::C, false, true, false)],
    },
    Entry {
        action: ActionId::Run,
        group: "队列",
        label: "运行工作流",
        id: "Comfy.QueuePrompt",
        defaults: &[Chord::new(Key::Enter, true, false, false)],
    },
    Entry {
        action: ActionId::Front,
        group: "队列",
        label: "优先排队",
        id: "Comfy.QueuePromptFront",
        defaults: &[Chord::new(Key::Enter, true, false, true)],
    },
    Entry {
        action: ActionId::ZoomIn,
        group: "视图",
        label: "放大",
        id: "Comfy.Canvas.ZoomIn",
        defaults: &[
            Chord::new(Key::Equals, false, true, false),
            Chord::new(Key::Plus, false, true, true),
            Chord::new(Key::Plus, false, true, false),
        ],
    },
    Entry {
        action: ActionId::ZoomOut,
        group: "视图",
        label: "缩小",
        id: "Comfy.Canvas.ZoomOut",
        defaults: &[Chord::new(Key::Minus, false, true, false)],
    },
    Entry {
        action: ActionId::Fit,
        group: "视图",
        label: "适应选区或整图",
        id: "Comfy.Canvas.FitView",
        defaults: &[Chord::new(Key::Period, false, false, false)],
    },
    Entry {
        action: ActionId::Hand,
        group: "视图",
        label: "手形工具",
        id: "Comfy.Canvas.Lock",
        defaults: &[Chord::new(Key::H, false, false, false)],
    },
    Entry {
        action: ActionId::Select,
        group: "视图",
        label: "选择工具",
        id: "Comfy.Canvas.Unlock",
        defaults: &[Chord::new(Key::V, false, false, false)],
    },
    Entry {
        action: ActionId::FitAll,
        group: "视图",
        label: "适应整图",
        id: "BetterCUI.FitAll",
        defaults: &[Chord::new(Key::F, false, false, false)],
    },
    Entry {
        action: ActionId::Panel,
        group: "面板控制",
        label: "显示或隐藏快捷键",
        id: "Workspace.ToggleBottomPanel.Shortcuts",
        defaults: &[Chord::new(Key::K, true, false, true)],
    },
    Entry {
        action: ActionId::Assets,
        group: "面板控制",
        label: "资产",
        id: "Workspace.ToggleSidebarTab.assets",
        defaults: &[Chord::new(Key::A, false, false, false)],
    },
    Entry {
        action: ActionId::Nodes,
        group: "面板控制",
        label: "节点库",
        id: "Workspace.ToggleSidebarTab.node-library",
        defaults: &[Chord::new(Key::N, false, false, false)],
    },
    Entry {
        action: ActionId::Models,
        group: "面板控制",
        label: "模型库",
        id: "Workspace.ToggleSidebarTab.model-library",
        defaults: &[Chord::new(Key::M, false, false, false)],
    },
    Entry {
        action: ActionId::Workflows,
        group: "面板控制",
        label: "工作流库",
        id: "Workspace.ToggleSidebarTab.workflows",
        defaults: &[Chord::new(Key::W, false, false, false)],
    },
    Entry {
        action: ActionId::Minimap,
        group: "面板控制",
        label: "小地图",
        id: "Comfy.Canvas.ToggleMinimap",
        defaults: &[Chord::new(Key::M, false, true, true)],
    },
];

impl ActionId {
    pub(super) fn entry(self) -> &'static Entry {
        ENTRIES.iter().find(|e| e.action == self).unwrap()
    }

    /// 新键上的 Alt 和 Shift 只参与匹配。真正的队列意图来自命令，防止改键变成中断。
    pub(crate) fn run_mods(self) -> Option<Modifiers> {
        let mut mods = Modifiers::COMMAND;
        match self {
            Self::Run => {}
            Self::Front => mods.shift = true,
            Self::Interrupt => mods.alt = true,
            _ => return None,
        }
        Some(mods)
    }

    fn target(self) -> Option<&'static str> {
        match self {
            Self::ZoomIn | Self::ZoomOut => Some("graph-canvas"),
            Self::Fit | Self::Pin | Self::Collapse | Self::Mute | Self::Bypass => {
                Some("graph-canvas-container")
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Chord {
    pub key: Key,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Chord {
    const fn new(key: Key, ctrl: bool, alt: bool, shift: bool) -> Self {
        Self {
            key,
            ctrl,
            alt,
            shift,
        }
    }
    pub(crate) fn event(key: Key, m: Modifiers) -> Self {
        Self::new(key, m.command || m.ctrl || m.mac_cmd, m.alt, m.shift)
    }
    fn key_name(self) -> &'static str {
        match self.key {
            Key::Minus => "-",
            Key::Plus => "+",
            Key::Equals => "=",
            Key::Period => ".",
            Key::Comma => ",",
            k => k.name(),
        }
    }
    pub(crate) fn label(self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        parts.push(self.key_name());
        parts.join("+")
    }

    /// 持续按住的平移、编辑键、系统剪贴板与独立的标签管理不经过此命令表。
    /// 不能让配置显示成功、实际却被更早的处理器截获。
    pub(super) fn validate(self) -> Result<()> {
        let Self {
            key,
            ctrl,
            alt,
            shift,
        } = self;
        let supported = key.name().len() == 1
            || matches!(
                key,
                Key::Equals | Key::Plus | Key::Minus | Key::Period | Key::Comma | Key::Enter
            )
            || (key >= Key::F1 && key <= Key::F24);
        ensure!(
            supported && (key != Key::Enter || ctrl),
            "此键用于输入或导航，请换一个组合"
        );
        let reserved = ctrl
            && (matches!(
                key,
                Key::C | Key::X | Key::V | Key::A | Key::Z | Key::Y | Key::D | Key::F
            ) || (!alt && matches!(key, Key::W | Key::N))
                || (key == Key::G && (shift || alt))
                || (key == Key::S && shift && !alt)
                || (key == Key::Comma && !alt && !shift));
        ensure!(
            !(reserved || alt && key == Key::F4),
            "{} 已用于系统、编辑或标签操作",
            self.label()
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Bindings(pub(super) Vec<(ActionId, Chord)>);

impl Default for Bindings {
    fn default() -> Self {
        Self(
            ENTRIES
                .iter()
                .flat_map(|e| e.defaults.iter().map(move |c| (e.action, *c)))
                .collect(),
        )
    }
}

impl Bindings {
    pub(super) fn owner(&self, chord: Chord) -> Option<ActionId> {
        // 单独重置被占用的一方时，原版仍让自定义组合优先。保留被遮住
        // 的默认值，等占用方删除或重置后即可重新生效，不会执行两次。
        self.0
            .iter()
            .filter(|(_, c)| *c == chord)
            .min_by_key(|(id, c)| id.entry().defaults.contains(c))
            .map(|&(id, _)| id)
    }
    pub(super) fn keys(&self, id: ActionId) -> impl Iterator<Item = Chord> + '_ {
        self.0
            .iter()
            .filter_map(move |&(a, c)| (id == a && self.owner(c) == Some(id)).then_some(c))
    }
    /// 先在副本里移动键位。原命令被覆盖后保持未绑定，直至用户显式还原它。
    pub(super) fn assign(&mut self, id: ActionId, old: Option<Chord>, new: Chord) -> Result<()> {
        new.validate()?;
        ensure!(
            self.owner(new) != Some(id) || old == Some(new),
            "此命令已经有这个快捷键"
        );
        if old == Some(new) {
            return Ok(());
        }
        if let Some(old) = old {
            self.remove(id, old);
        }
        if let Some(other) = self.owner(new) {
            self.remove(other, new);
        }
        // 若用户正在恢复被遮住的默认键，本行可能已保存同一默认值。
        self.remove(id, new);
        self.0.push((id, new));
        Ok(())
    }
    /// 只删除当前行的键位，以免误删其他命令重置后暂时被遮住的默认键。
    pub(super) fn remove(&mut self, id: ActionId, chord: Chord) {
        self.0.retain(|&pair| pair != (id, chord));
    }
    pub(super) fn reset(&mut self, id: ActionId) {
        let keys = id.entry().defaults;
        self.0.retain(|&(a, _)| id != a);
        self.0.extend(keys.iter().map(|&c| (id, c)));
    }

    /// 与前端预设相同，分别记录默认键的解除和新键。先解除再新增，覆盖后重启
    /// 才不会让旧命令抢回同一组合。只读本程序可识别的预设，解析失败不回写。
    pub(super) fn encode(&self) -> Result<Vec<u8>> {
        fn difference(a: &Bindings, b: &Bindings, defaults: bool) -> Vec<V> {
            a.0.iter()
                .filter(|v| !b.0.contains(v))
                .map(|&(id, c)| {
                    let name = c.key_name();
                    let key = if name.len() == 1 {
                        name.to_ascii_lowercase()
                    } else {
                        name.to_owned()
                    };
                    let mut binding = json!({
                        "commandId": id.entry().id,
                        "combo": {"key": key, "ctrl": c.ctrl, "alt": c.alt, "shift": c.shift}
                    });
                    if defaults && let Some(target) = id.target() {
                        binding["targetElementId"] = json!(target);
                    }
                    binding
                })
                .collect()
        }
        let default = Self::default();
        Ok(serde_json::to_vec_pretty(
            &json!({"name":"Better-CUI","newBindings":difference(self,&default,false),"unsetBindings":difference(&default,self,true)}),
        )?)
    }
    pub(super) fn decode(bytes: &[u8]) -> Result<Self> {
        let doc: V = serde_json::from_slice(bytes)?;
        let mut out = Self::default();
        for field in ["unsetBindings", "newBindings"] {
            for item in doc[field].as_array().context("键位预设缺少数组")? {
                let entry = ENTRIES
                    .iter()
                    .find(|e| item["commandId"] == e.id)
                    .context("未支持的键位命令")?;
                let combo = &item["combo"];
                let flag = |k: &str| -> Result<bool> {
                    Ok(match combo.get(k) {
                        None => false,
                        Some(v) => v.as_bool().context("键位修饰键类型错误")?,
                    })
                };
                let name = combo["key"].as_str().context("缺少键名")?;
                let key = Key::from_name(name).context("不支持此键名")?;
                let chord = Chord::new(key, flag("ctrl")?, flag("alt")?, flag("shift")?);
                chord.validate()?;
                if field == "unsetBindings" {
                    out.0.retain(|v| *v != (entry.action, chord));
                } else {
                    ensure!(
                        !out.0.iter().any(|(id, c)| *c == chord
                            && (!id.entry().defaults.contains(c) || *id == entry.action)),
                        "预设中含重复键位"
                    );
                    out.0.push((entry.action, chord));
                }
            }
        }
        Ok(out)
    }
}
