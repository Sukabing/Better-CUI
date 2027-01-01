//! ComfyUI 的导航预设是两个独立动作的快捷设置。自定义只改变预设名，
//! 从自定义手工改回相同的动作也不应擅自切回预设。
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    #[default]
    Legacy,
    Standard,
    Custom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Left {
    #[default]
    Panning,
    Select,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Wheel {
    #[default]
    Zoom,
    Panning,
}

pub(crate) const MODE: &str = "Comfy.Canvas.NavigationMode";
pub(crate) const LEFT: &str = "Comfy.Canvas.LeftMouseClickBehavior";
pub(crate) const WHEEL: &str = "Comfy.Canvas.MouseWheelScroll";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Options {
    #[serde(rename = "Comfy.Canvas.NavigationMode")]
    pub mode: Mode,
    #[serde(rename = "Comfy.Canvas.LeftMouseClickBehavior")]
    pub left: Left,
    #[serde(rename = "Comfy.Canvas.MouseWheelScroll")]
    pub wheel: Wheel,
}

impl Options {
    pub fn preset(&mut self, mode: Mode) {
        self.mode = mode;
        (self.left, self.wheel) = match mode {
            Mode::Legacy => (Left::Panning, Wheel::Zoom),
            Mode::Standard => (Left::Select, Wheel::Panning),
            Mode::Custom => return,
        };
    }

    /// 读取旧版只存预设名的配置时，只补齐缺失动作，尊重已有的独立选项。
    pub fn restore(&mut self, saved: &serde_json::Map<String, serde_json::Value>) {
        let mut preset = *self;
        preset.preset(self.mode);
        if !saved.contains_key(LEFT) {
            self.left = preset.left;
        }
        if !saved.contains_key(WHEEL) {
            self.wheel = preset.wheel;
        }
        // 已存子项与预设冲突时，原版保留两个动作并将显示模式改成自定义。
        self.edited();
    }

    pub fn edited(&mut self) {
        let mut expected = *self;
        expected.preset(self.mode);
        if *self != expected {
            self.mode = Mode::Custom;
        }
    }
}

impl super::Canvas {
    /// egui 的正方向与浏览器 deltaY 相反。画布 offset 已是屏幕逻辑点，
    /// 不再除以 zoom。每个滚轮事件独立处理，禁止对平滑尾帧再应用一次。
    pub(super) fn wheel_input(
        &mut self,
        ctx: &egui::Context,
        anchor: egui::Pos2,
        area: egui::Rect,
    ) {
        use egui::{MouseWheelUnit, Vec2, vec2};
        let nav = super::camera::Navigation::read(ctx);
        let line = ctx.options(|o| o.input_options.line_scroll_speed);
        let old = (self.zoom, self.offset);
        ctx.input(|input| {
            for event in &input.events {
                let egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } = event
                else {
                    continue;
                };
                if !delta.is_finite() || *delta == Vec2::ZERO {
                    continue;
                }
                let ctrl_zoom =
                    (modifiers.ctrl || modifiers.command) && !modifiers.shift && !modifiers.alt;
                if nav.controls.wheel == Wheel::Panning && !ctrl_zoom {
                    // 只有竖直滚轮才使用 Shift 换轴，二维触摸板的横向分量照常保留。
                    let direction = if modifiers.shift && delta.x == 0. {
                        vec2(delta.y, 0.)
                    } else {
                        *delta
                    };
                    let points = match unit {
                        MouseWheelUnit::Point => direction,
                        MouseWheelUnit::Line => direction * line,
                        MouseWheelUnit::Page => direction * area.size(),
                    };
                    // LiteGraph 1.58.5 鼠标系数，原版 120 点滚轮得到 120.99996 点。
                    let next = self.offset + points * 1.008333;
                    if next.is_finite() {
                        self.camera = Default::default();
                        self.offset = next;
                    }
                } else if delta.y != 0. {
                    // 缩放按方向走一档，与滚动距离无关，反向事件在倍率边界不能合并。
                    self.input_zoom(
                        anchor,
                        if delta.y > 0. {
                            nav.wheel
                        } else {
                            nav.wheel.recip()
                        },
                    );
                }
            }
        });
        if (self.zoom, self.offset) != old {
            ctx.request_repaint();
        }
    }
}
