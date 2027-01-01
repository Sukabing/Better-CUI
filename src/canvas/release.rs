//! 松线动作按鼠标释放时的修饰键分流。当前窗口的各工作流共用设置，
//! 不能从拖动起点的 Shift 推断弹窗，也不能把偏好存入工作流。
use super::LinkStart;
use egui::{Context, Id, Pos2};

/// 两个点均为世界坐标。悬空边和分支起点可以位于分线点上，单凭逻辑端口
/// 无法重建菜单下方的预览。弹窗打开后即使视口移动也要保持原有路径。
#[derive(Clone, Copy)]
pub(crate) struct Wire {
    pub start: LinkStart,
    pub origin: Pos2,
    pub at: Pos2,
}
use serde::{Deserialize, Serialize};

pub(crate) const SUGGESTIONS: std::ops::RangeInclusive<usize> = 1..=100;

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
