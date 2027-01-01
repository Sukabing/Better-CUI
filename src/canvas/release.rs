//! 松线动作按鼠标释放时的修饰键分流。当前窗口的各工作流共用设置，
//! 不能从拖动起点的 Shift 推断弹窗，也不能把偏好存入工作流。
use super::LinkStart;
use egui::{Context, Id, Pos2};
use serde::{Deserialize, Serialize};

/// 两个点均为世界坐标。悬空边和分支起点可以位于分线点上，单凭逻辑端口
/// 无法重建菜单下方的预览。弹窗打开后即使视口移动也要保持原有路径。
#[derive(Clone, Copy)]
pub(crate) struct Wire {
    pub start: LinkStart,
    pub origin: Pos2,
    pub at: Pos2,
}

pub(crate) const SUGGESTIONS: std::ops::RangeInclusive<usize> = 1..=100;

/// Better-CUI 的扩展在按下端口时选择拖动方向，独立于原版松手时的两个动作。
/// 新窗口或旧设置文件没有显式启用时，沿用原版对组合键的处理。
pub(crate) fn reverse_enabled(ctx: &Context) -> bool {
    ctx.data(|d| {
        d.get_temp(Id::unique("canvas-reverse-link"))
            .unwrap_or(false)
    })
}

/// 仅更新当前窗口，持久化统一由画面设置在帧末处理。
pub(crate) fn set_reverse(ctx: &Context, enabled: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::unique("canvas-reverse-link"), enabled));
}

/// Ctrl 快捷留线头仅覆盖可悬空的松线动作。默认关闭时，按住 Ctrl
/// 松手与普通松线一致，菜单中的「添加分线点」仍可单独使用。
pub(crate) fn park_enabled(ctx: &Context) -> bool {
    ctx.data(|d| {
        d.get_temp(Id::unique("canvas-park-on-ctrl"))
            .unwrap_or(false)
    })
}

/// 与起拖方向独立，切换此开关不改写普通松线和 Shift 松线的动作。
pub(crate) fn set_park(ctx: &Context, enabled: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::unique("canvas-park-on-ctrl"), enabled));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Behavior {
    #[serde(rename = "search box")]
    Search,
    #[serde(rename = "context menu")]
    Menu,
    #[serde(rename = "no action")]
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Options {
    #[serde(rename = "Comfy.LinkRelease.Action")]
    pub plain: Behavior,
    #[serde(rename = "Comfy.LinkRelease.ActionShift")]
    pub shift: Behavior,
    /// 只限制快捷建议，包含列表首项 Reroute。搜索结果与分类目录不受此限制。
    #[serde(rename = "Comfy.NodeSuggestions.number")]
    pub count: usize,
}

impl Default for Options {
    fn default() -> Self {
        // 对齐前端 1.24.1 起新安装的默认值。已有的两个动作可分别覆盖。
        Self {
            plain: Behavior::Search,
            shift: Behavior::Menu,
            count: 5,
        }
    }
}

impl Options {
    pub fn read(ctx: &Context) -> Self {
        ctx.data(|d| d.get_temp(Id::unique("canvas-release")).unwrap_or_default())
    }

    pub fn set(self, ctx: &Context) {
        ctx.data_mut(|d| d.insert_temp(Id::unique("canvas-release"), self));
    }
}
