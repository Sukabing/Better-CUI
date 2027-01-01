//! 本地画布偏好与文档、后端账号及键位文件相互独立。
//! 只为交互窗口创建存储，批处理和探针始终从显式启动参数开始。
use super::{App, shortcut_panel::storage::Storage};
use crate::{
    canvas::{autopan, camera::Navigation, links::Style, minimap::Minimap, navigation, release},
    gallery::Gallery,
    layout::grid::Grid,
    route_view::Mode,
};
use anyhow::{Context as _, Result, ensure};
use egui::{Context, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::Path;

#[cfg(test)]
mod tests;

/// 仅收集用户可以修改的字段。平移量、缩放倍率、临时选区、小地图纹理都由窗口持有。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Values {
    #[serde(flatten)]
    controls: navigation::Options,
    #[serde(flatten)]
    release: release::Options,
    #[serde(rename = "BetterCUI.ReverseLink")]
    reverse_link: bool,
    #[serde(rename = "BetterCUI.ParkOnCtrl")]
    park_on_ctrl: bool,
    #[serde(rename = "Comfy.NodeSearchBoxImpl.FollowCursor")]
    follow_cursor: bool,
    #[serde(rename = "Comfy.NodeSearchBoxImpl.NodePreview")]
    node_preview: bool,
    #[serde(rename = "Comfy.LinkRenderMode")]
    mode: i8,
    #[serde(rename = "Comfy.Graph.ZoomSpeed")]
    zoom: f32,
    #[serde(rename = "Comfy.Graph.CtrlShiftZoom")]
    quick: bool,
    #[serde(rename = "Comfy.Graph.AutoPanSpeed")]
    pan: u16,
    #[serde(rename = "Comfy.SnapToGrid.GridSize")]
    grid: u16,
    #[serde(rename = "pysssss.SnapToGrid")]
    snap: bool,
    #[serde(rename = "Comfy.GroupSelectedNodes.Padding")]
    padding: u8,
    #[serde(rename = "Comfy.Node.AllowImageSizeDraw")]
    sizes: bool,
    #[serde(rename = "Comfy.Node.MiddleClickRerouteNode")]
    middle_reroute: bool,
    #[serde(rename = "Comfy.Minimap.Visible")]
    visible: bool,
    #[serde(rename = "Comfy.Minimap.NodeColors")]
    colors: bool,
    #[serde(rename = "Comfy.Minimap.ShowLinks")]
    links: bool,
    #[serde(rename = "Comfy.Minimap.ShowGroups")]
    groups: bool,
    #[serde(rename = "Comfy.Minimap.RenderBypassState")]
    bypass: bool,
    #[serde(rename = "Comfy.Minimap.RenderErrorState")]
    errors: bool,
}

impl Values {
    fn read(ctx: &Context, map: &Minimap) -> Self {
        let style = Style::read(ctx);
        let nav = Navigation::read(ctx);
        let grid = Grid::read(ctx);
        Self {
            mode: match (style.visible, style.mode) {
                (false, _) => -1,
                (_, Mode::Straight) => 0,
                (_, Mode::Linear) => 1,
                (_, Mode::Spline) => 2,
            },
            controls: nav.controls,
            release: release::Options::read(ctx),
            reverse_link: release::reverse_enabled(ctx),
            park_on_ctrl: release::park_enabled(ctx),
            follow_cursor: super::picker::follow(ctx),
            node_preview: super::picker::preview_enabled(ctx),
            zoom: nav.wheel,
            quick: nav.ctrl_shift,
            pan: autopan::speed(ctx),
            grid: grid.step,
            snap: grid.always,
            padding: grid.padding,
            sizes: Gallery::show_sizes(ctx),
            middle_reroute: nav.middle_reroute,
            visible: map.visible,
            colors: map.colors,
            links: map.links,
            groups: map.groups,
            bypass: map.bypass,
            errors: map.errors,
        }
    }

    /// 用本次窗口的默认值补齐缺失项。先验证整份配置，避免加载半份后才发现错误。
    fn overlay(self, saved: &Map<String, Value>) -> Result<Self> {
        let mut full = serde_json::to_value(self)?;
        full.as_object_mut().unwrap().extend(saved.clone());
        let mut next: Self = serde_json::from_value(full).context("设置字段类型错误")?;
        next.controls.restore(saved);
        ensure!(
            (-1..=2).contains(&next.mode)
                && (1.01..=2.5).contains(&next.zoom)
                && next.pan <= 30
                && (1..=500).contains(&next.grid)
                && next.padding <= 100
                && release::SUGGESTIONS.contains(&next.release.count),
            "画布设置超出可用范围"
        );
        Ok(next)
    }

    fn apply(self, ctx: &Context, map: &mut Minimap) {
        // 隐藏后再勾选「显示画布连线」恢复本次窗口的上一个可见模式。
        Style {
            visible: self.mode != -1,
            mode: match self.mode {
                0 => Mode::Straight,
                1 => Mode::Linear,
                2 => Mode::Spline,
                _ => Style::read(ctx).mode,
            },
        }
        .set(ctx);
        Navigation {
            controls: self.controls,
            wheel: self.zoom,
            ctrl_shift: self.quick,
            middle_reroute: self.middle_reroute,
        }
        .set(ctx);
        self.release.set(ctx);
        release::set_reverse(ctx, self.reverse_link);
        release::set_park(ctx, self.park_on_ctrl);
        super::picker::set_follow(ctx, self.follow_cursor);
        super::picker::set_preview(ctx, self.node_preview);
        autopan::set_speed(ctx, self.pan);
        Grid {
            step: self.grid,
            always: self.snap,
            padding: self.padding,
        }
        .set(ctx);
        Gallery::set_sizes(ctx, self.sizes);
        map.visible = self.visible;
        map.colors = self.colors;
        map.links = self.links;
        map.groups = self.groups;
        map.bypass = self.bypass;
        map.errors = self.errors;
        ctx.request_repaint();
    }
}

struct Session {
    file: Storage,
    saved: Map<String, Value>,
    baseline: Values,
}
impl Session {
    /// 比较运行时状态而非默认值。不把命令行覆盖或未来版本新增的字段误写成当前偏好。
    fn save(&mut self, now: Values) -> Result<()> {
        let before = serde_json::to_value(self.baseline)?;
        let mut merged = self.saved.clone();
        for (id, value) in serde_json::to_value(now)?.as_object().unwrap() {
            if before[id] != *value {
                merged.insert(id.clone(), value.clone());
            }
        }
        // 旧配置可能只保存了预设名。若只落盘新改的一项，重新打开自定义模式
        // 时另一项会退回默认值。仅导航发生变化时才一起保存三个字段。
        if self.baseline.controls != now.controls {
            let fields = serde_json::to_value(now.controls)?;
            merged.extend(fields.as_object().unwrap().clone());
        }
        self.file.write(&serde_json::to_vec_pretty(&merged)?)?;
        self.saved = merged;
        self.baseline = now;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Preferences {
    session: Option<Session>,
    issue: Option<String>,
    cli_links: bool,
    cli_minimap: bool,
}

impl App {
    #[cfg(all(windows, feature = "metrics"))]
    pub(crate) fn settings_open(&self) -> bool {
        !self.shortcut_panel.manager_closed()
    }

    /// 入口在加载用户偏好前就已设置命令行参数，显式参数只覆盖这次启动。
    pub(crate) fn view_overrides(&mut self, links: bool, minimap: bool) {
        self.preferences.cli_links = links;
        self.preferences.cli_minimap = minimap;
    }

    pub(crate) fn load_preferences(&mut self, ctx: &Context, path: &Path) {
        if let Err(e) = self.open_preferences(ctx, path) {
            self.preference_error(format!("未载入画布设置 · {e:#}"));
        }
    }
    fn open_preferences(&mut self, ctx: &Context, path: &Path) -> Result<()> {
        let (file, bytes) = Storage::open(path)?;
        let saved: Map<String, Value> = match bytes {
            Some(data) => serde_json::from_slice(&data)?,
            None => Map::new(),
        };
        let initial = Values::read(ctx, &self.minimap);
        let mut baseline = initial.overlay(&saved)?;
        if self.preferences.cli_links {
            baseline.mode = initial.mode;
        }
        if self.preferences.cli_minimap {
            baseline.visible = initial.visible;
        }
        if initial != baseline {
            baseline.apply(ctx, &mut self.minimap);
        }
        self.preferences.session = Some(Session {
            file,
            saved,
            baseline,
        });
        self.preferences.issue = None;
        Ok(())
    }

    fn preference_error(&mut self, detail: String) {
        let text = format!("{detail} · 本窗口修改仅临时生效");
        self.preferences.session = None;
        self.preferences.issue = Some(text.clone());
        self.status = text;
    }

    /// 在完整一帧后捕获各菜单和快捷键的变更。拖滑块时立即预览，松手才写盘。
    /// 发生外部冲突停止重试，不在每次重绘时覆盖文件或反复显示错误。
    pub(crate) fn save_preferences(&mut self, ctx: &Context) {
        let Some(session) = &mut self.preferences.session else {
            return;
        };
        if ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let now = Values::read(ctx, &self.minimap);
        if now != session.baseline
            && let Err(e) = session.save(now)
        {
            self.preference_error(format!("无法保存画布设置 · {e:#}"));
        }
    }

    pub(super) fn manage_preferences(&mut self, ctx: &Context) -> bool {
        if self.shortcut_panel.manager_closed() {
            return false;
        }
        let original = Values::read(ctx, &self.minimap);
        let mut next = original;
        self.shortcut_panel
            .manage(ctx, &mut next, self.preferences.issue.as_deref());
        if original != next {
            next.apply(ctx, &mut self.minimap);
        }
        true
    }
}

impl Values {
    /// 搜索同时匹配本地化标题、分组和设置 ID。只改当前命中的字段，
    /// 在原有菜单、设置页和键盘之间切换时不使用可能过期的表单副本。
    pub(super) fn show(&mut self, ui: &mut Ui, search: &mut String) {
        ui.add(
            egui::TextEdit::singleline(search)
                .hint_text("搜索设置...")
                .desired_width(f32::INFINITY),
        );
        let query = search.trim().to_lowercase();
        // egui 的浮层默认只分配约 400 点。固定可滚动区域，既避免宽屏时
        // 将半行控件裁在下边缘，也不让搜索结果数量改变弹窗和输入框位置。
        let height = (ui.ctx().content_rect().height() - 195.).clamp(80., 530.);
        egui::ScrollArea::vertical()
            .id_salt("canvas-options")
            .min_scrolled_height(height)
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut last = "";
                let mut row =
                    |group: &'static str,
                     id: &str,
                     label: &str,
                     control: &mut dyn FnMut(&mut Ui, &str)| {
                        if ![group, id, label]
                            .iter()
                            .any(|text| text.to_lowercase().contains(&query))
                        {
                            return;
                        }
                        if last != group {
                            ui.add_space(8.);
                            ui.strong(group);
                            ui.separator();
                            last = group;
                        }
                        ui.push_id(id, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                control(ui, label);
                            })
                            .response
                            .on_hover_text(id);
                        });
                    };
                use navigation::{Left, Mode as Preset, Wheel};
                row(
                    "画布导航",
                    navigation::MODE,
                    "画布导航模式",
                    &mut |ui, text| {
                        ui.label(text);
                        let labels = [
                            (Preset::Standard, "标准（新）"),
                            (Preset::Legacy, "拖动画布"),
                            (Preset::Custom, "自定义"),
                        ];
                        let current = self.controls.mode;
                        let label = labels.iter().find(|(p, _)| *p == current).unwrap().1;
                        egui::ComboBox::from_id_salt("preset")
                            .selected_text(label)
                            .show_ui(ui, |ui| {
                                for (preset, label) in labels {
                                    if ui.selectable_label(preset == current, label).clicked() {
                                        self.controls.preset(preset);
                                    }
                                }
                            });
                    },
                );
                row(
                    "画布导航",
                    navigation::LEFT,
                    "左键点击行为",
                    &mut |ui, text| {
                        ui.label(text);
                        let previous = self.controls.left;
                        ui.radio_value(&mut self.controls.left, Left::Panning, "平移");
                        ui.radio_value(&mut self.controls.left, Left::Select, "选择");
                        if previous != self.controls.left {
                            self.controls.edited();
                        }
                    },
                );
                row(
                    "画布导航",
                    navigation::WHEEL,
                    "鼠标滚轮滚动",
                    &mut |ui, text| {
                        ui.label(text);
                        let previous = self.controls.wheel;
                        ui.radio_value(&mut self.controls.wheel, Wheel::Zoom, "放大/缩小");
                        ui.radio_value(&mut self.controls.wheel, Wheel::Panning, "平移");
                        if previous != self.controls.wheel {
                            self.controls.edited();
                        }
                    },
                );
                row(
                    "画布",
                    "pysssss.SnapToGrid",
                    "始终吸附到网格",
                    &mut |ui, text| {
                        ui.checkbox(&mut self.snap, text);
                    },
                );
                row(
                    "画布",
                    "Comfy.SnapToGrid.GridSize",
                    "吸附网格大小",
                    &mut |ui, text| {
                        ui.label(text);
                        ui.add(egui::Slider::new(&mut self.grid, 1..=500));
                    },
                );
                row(
                    "画布",
                    "Comfy.Graph.CtrlShiftZoom",
                    "启用快速缩放快捷键（Ctrl + Shift + 拖动）",
                    &mut |ui, text| {
                        ui.checkbox(&mut self.quick, text);
                    },
                );
                row(
                    "画布",
                    "Comfy.Graph.ZoomSpeed",
                    "画布缩放速度",
                    &mut |ui, text| {
                        ui.label(text);
                        ui.add(
                            egui::Slider::new(&mut self.zoom, 1.01..=2.5)
                                .step_by(0.01)
                                .fixed_decimals(2),
                        )
                        .on_hover_text("只影响画布滚轮缩放");
                    },
                );
                row(
                    "画布",
                    "Comfy.Graph.AutoPanSpeed",
                    "自动平移速度",
                    &mut |ui, text| {
                        ui.label(text);
                        ui.add(egui::Slider::new(&mut self.pan, 0..=30))
                            .on_hover_text("拖向画布边缘时的最大速度，设为 0 关闭");
                    },
                );
                row(
                    "画面",
                    "Comfy.LinkRenderMode",
                    "连线渲染样式",
                    &mut |ui, text| {
                        ui.label(text);
                        for (mode, label) in
                            [(2, "曲线"), (1, "斜折线"), (0, "直角线"), (-1, "隐藏")]
                        {
                            ui.selectable_value(&mut self.mode, mode, label);
                        }
                    },
                );
                row(
                    "分组",
                    "Comfy.GroupSelectedNodes.Padding",
                    "选定节点的组内边距",
                    &mut |ui, text| {
                        ui.label(text);
                        ui.add(egui::Slider::new(&mut self.padding, 0..=100));
                    },
                );
                row(
                    "节点控件",
                    "Comfy.Node.AllowImageSizeDraw",
                    "在预览下方显示图片尺寸",
                    &mut |ui, text| {
                        ui.checkbox(&mut self.sizes, text);
                    },
                );
                row(
                    "节点控件",
                    "Comfy.Node.MiddleClickRerouteNode",
                    "中键点击端口添加转接节点",
                    &mut |ui, text| {
                        ui.checkbox(&mut self.middle_reroute, text).on_hover_text(
                            "点击已连线的输入端口会替换原连线。关闭此项仍可中键拖动画布。",
                        );
                    },
                );
                for (id, label, target) in [
                    (
                        "Comfy.LinkRelease.Action",
                        "释放连线时的操作",
                        &mut self.release.plain,
                    ),
                    (
                        "Comfy.LinkRelease.ActionShift",
                        "释放连线时的操作（Shift）",
                        &mut self.release.shift,
                    ),
                ] {
                    row("松线", id, label, &mut |ui, text| {
                        ui.label(text);
                        let label = |action| match action {
                            release::Behavior::Search => "搜索框",
                            release::Behavior::Menu => "上下文菜单",
                            release::Behavior::None => "无操作",
                        };
                        // 外层 row 使用原版设置 ID 分隔两个控件，即使值相同也独立展开。
                        egui::ComboBox::from_id_salt("release")
                            .selected_text(label(*target))
                            .show_ui(ui, |ui| {
                                use release::Behavior::{Menu, None, Search};
                                for behavior in [Menu, Search, None] {
                                    ui.selectable_value(target, behavior, label(behavior));
                                }
                            });
                    });
                }
                row(
                    "松线",
                    "Comfy.NodeSuggestions.number",
                    "节点建议数量",
                    &mut |ui, text| {
                        ui.label(text);
                        ui.add(egui::Slider::new(
                            &mut self.release.count,
                            release::SUGGESTIONS,
                        ))
                        .on_hover_text("包含转接节点，仅限制快捷建议数量。");
                    },
                );
                for (id, label, target) in [
                    ("Comfy.NodeSearchBoxImpl.FollowCursor", "搜索添加后跟随光标", &mut self.follow_cursor),
                    ("Comfy.NodeSearchBoxImpl.NodePreview", "显示搜索节点预览", &mut self.node_preview),
                ] {
                    row("节点搜索", id, label, &mut |ui, text| {
                        ui.checkbox(target, text);
                    });
                }
                for (id, label, target) in [
                    ("Comfy.Minimap.Visible", "显示小地图", &mut self.visible),
                    ("Comfy.Minimap.NodeColors", "使用节点原色", &mut self.colors),
                    ("Comfy.Minimap.ShowLinks", "显示连线", &mut self.links),
                    ("Comfy.Minimap.ShowGroups", "显示分组", &mut self.groups),
                    (
                        "Comfy.Minimap.RenderBypassState",
                        "标识旁路节点",
                        &mut self.bypass,
                    ),
                    (
                        "Comfy.Minimap.RenderErrorState",
                        "标识缺失节点",
                        &mut self.errors,
                    ),
                ] {
                    row("小地图", id, label, &mut |ui, text| {
                        ui.checkbox(target, text);
                    });
                }
                row(
                    "Better-CUI 扩展",
                    "BetterCUI.ReverseLink",
                    "启用反向接线（Ctrl+Alt+Shift）",
                    &mut |ui, text| {
                        ui.checkbox(&mut self.reverse_link, text)
                            .on_hover_text("按住组合键拖动已连接的输入，保留输入并另选上游。空输入不受此开关影响。");
                    },
                );
                row(
                    "Better-CUI 扩展",
                    "BetterCUI.ParkOnCtrl",
                    "按住 Ctrl 松线时保留线头",
                    &mut |ui, text| {
                        ui.checkbox(&mut self.park_on_ctrl, text)
                            .on_hover_text("先从输出或空输入拉出线，再按住 Ctrl 在空白处松手。关闭时按普通松线设置处理。");
                    },
                );
                if last.is_empty() {
                    ui.weak("未找到匹配的设置");
                }
            });
    }
}
