//! 原版句号键按所选项目的世界坐标适应视口。键盘与底栏共用此路径，
//! F 和文件首次打开仍使用整图布局，二者不改写文档中的缩放或节点坐标。
use super::*;
use crate::route_view::POINT_RADIUS;

/// LiteGraph 的滚轮速度独立于菜单的固定 1.1 倍、触摸板捏合和小地图。
/// 窗口共享设置，不能随工作流携带或被某个标签的视口快照覆盖。
#[derive(Clone, Copy)]
pub(crate) struct Navigation {
    pub controls: navigation::Options,
    pub wheel: f32,
    pub ctrl_shift: bool,
    /// 仅控制中键单击端口的建点行为。关闭后中键拖动仍可平移画布。
    pub middle_reroute: bool,
}
impl Default for Navigation {
    fn default() -> Self {
        Self {
            controls: Default::default(),
            wheel: 1.1,
            ctrl_shift: true,
            middle_reroute: true,
        }
    }
}
impl Navigation {
    pub fn read(ctx: &egui::Context) -> Self {
        ctx.data(|d| {
            d.get_temp(egui::Id::unique("canvas-navigation"))
                .unwrap_or_default()
        })
    }
    pub fn set(self, ctx: &egui::Context) {
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique("canvas-navigation"), self));
    }
}

#[derive(Default)]
pub(super) enum Motion {
    #[default]
    Idle,
    Frame,
    Zoom(f32),
    Moving {
        start: f64,
        from: View,
        bounds: Rect,
    },
}

/// 保存视口中心在世界中的位置。LiteGraph 以世界单位存储偏移，
/// Rust 的 offset 是屏幕单位，直接插值屏幕偏移会让远处小节点在途中偏离。
#[derive(Clone, Copy)]
pub(super) struct View {
    center: Pos2,
    zoom: f32,
}

impl View {
    fn target(bounds: Rect, viewport: Rect) -> Self {
        // 原版在包围框四周各留 10，然后至少按 300×300 计算，使用视口的 75%。
        let size = bounds.expand(10.).size().max(Vec2::splat(300.));
        let z = 0.75 * (viewport.width() / size.x).min(viewport.height() / size.y);
        Self {
            center: bounds.center(),
            zoom: z.clamp(0.005, 10.),
        }
    }
    fn between(self, to: Self, t: f32) -> Self {
        if t >= 1. {
            return to;
        }
        let k = if t < 0.5 {
            2. * t * t
        } else {
            1. - 2. * (1. - t).powi(2)
        };
        // 原版线性插值视口两边的世界坐标，因此插值的是可见跨度（缩放倒数）。
        Self {
            center: self.center.lerp(to.center, k),
            zoom: ((1. - k) / self.zoom + k / to.zoom).recip(),
        }
    }
}

impl Canvas {
    /// LiteGraph 在 Ctrl+Shift 按下鼠标时拦截选择和编辑，手形工具同样适用。
    /// 垂直移动 100 个逻辑像素改变 1.0 倍率，始终围绕按下位置缩放。
    /// 松开任一修饰键只暂停缩放，直到松开鼠标前不把本次操作交给下层控件。
    pub(super) fn drag_zoom(&mut self, res: &egui::Response, pos: Pos2) -> bool {
        let primary = egui::PointerButton::Primary;
        if self.drag.is_none()
            && (res.is_pointer_button_down_on() || res.clicked_by(primary))
            && Navigation::read(&res.ctx).ctrl_shift
            && let Some(origin) = res.ctx.input(|i| {
                i.events.iter().rev().find_map(|event| match event {
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed: true,
                        modifiers,
                    } if *button == primary
                        && modifiers.ctrl
                        && modifiers.shift
                        && !modifiers.alt =>
                    {
                        Some(*pos)
                    }
                    _ => None,
                })
            })
        {
            self.empty_click = None;
            self.drag = Some(Drag::Zoom(origin, self.zoom));
        }
        let Some(Drag::Zoom(origin, initial)) = self.drag else {
            return false;
        };
        let (held, active) = res.ctx.input(|i| {
            (
                i.pointer.primary_down() && i.focused,
                i.modifiers.ctrl && i.modifiers.shift,
            )
        });
        if !held {
            self.drag = None;
        } else if active && pos.is_finite() && (pos.y != origin.y || self.zoom != initial) {
            let target = initial - (pos.y - origin.y) / 100.;
            self.input_zoom(origin, target / self.zoom);
        }
        res.ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
        true
    }

    /// 仅在按键或菜单触发时遍历一次。多选按显式选中的对象取并集，不展开框内节点。
    /// 没有选区时遍历原版 positionableItems 对应的节点、分组、分线点。
    fn frame_bounds(&self, layout: &Geometry, g: &V) -> Option<Rect> {
        let groups = self.selected_groups();
        let all = self.selected.is_empty() && self.points.is_empty() && groups.is_empty();
        let mut bounds = Rect::NOTHING;
        let mut include = |r: Rect| {
            if r.is_finite() && r.is_positive() {
                bounds = bounds.union(r);
            }
        };
        if all {
            for &rect in &layout.rects {
                include(rect);
            }
        } else {
            for &idx in &self.selected {
                if let Some(&rect) = layout.rects.get(idx) {
                    include(rect);
                }
            }
        }
        if all || !groups.is_empty() {
            for (idx, item) in list(&g["groups"]).iter().enumerate() {
                if all || groups.contains(&idx) {
                    let b = &item["bounding"];
                    include(Rect::from_min_size(
                        pos2(num(&b[0]), num(&b[1])),
                        vec2(num(&b[2]), num(&b[3])),
                    ));
                }
            }
        }
        if all || !self.points.is_empty() {
            for mark in &layout.links.marks {
                if all || self.points.contains(&mark.id) {
                    include(Rect::from_center_size(
                        mark.pos,
                        Vec2::splat(2. * POINT_RADIUS),
                    ));
                }
            }
        }
        bounds.is_positive().then_some(bounds)
    }

    pub(crate) fn frame_selection(&mut self) {
        if self.drag.is_none() {
            self.camera = Motion::Frame;
            self.fit = false;
            self.focus_node = None;
        }
    }

    pub(crate) fn step_zoom(&mut self, inward: bool) {
        if self.drag.is_none() {
            self.camera = Motion::Zoom(if inward { 1.1 } else { 1. / 1.1 });
            self.fit = false;
            self.focus_node = None;
        }
    }

    /// 在侧栏与工具栏确定可见区域后执行。指针按下或滚轮输入必须能接管动画，
    /// 否则接线、拖动节点和在小地图中定位都会遇到持续移动的目标。
    pub(super) fn move_camera(
        &mut self,
        ctx: &egui::Context,
        layout: &Geometry,
        g: &V,
        viewport: Rect,
    ) {
        if matches!(self.camera, Motion::Idle) {
            return;
        }
        if !viewport.is_positive()
            || self.drag.is_some()
            || ctx.input(|i| {
                i.pointer.any_down()
                    || i.events
                        .iter()
                        .any(|e| matches!(e, egui::Event::MouseWheel { .. }))
            })
        {
            self.camera = Motion::Idle;
            return;
        }
        let now = ctx.input(|i| i.time);
        let (start, from, bounds) = match std::mem::take(&mut self.camera) {
            Motion::Idle => return,
            Motion::Zoom(scale) => {
                let scale = if (self.zoom * scale - 1.).abs() < 0.01 {
                    1. / self.zoom
                } else {
                    scale
                };
                self.zoom_at(viewport.center(), scale);
                ctx.request_repaint();
                return;
            }
            Motion::Frame => {
                let Some(bounds) = self.frame_bounds(layout, g) else {
                    return;
                };
                (
                    now,
                    View {
                        center: self.world(viewport.center()),
                        zoom: self.zoom,
                    },
                    bounds,
                )
            }
            Motion::Moving {
                start,
                from,
                bounds,
            } => (start, from, bounds),
        };
        let t = ((now - start) / 0.350).clamp(0., 1.) as f32;
        let view = from.between(View::target(bounds, viewport), t);
        self.zoom = view.zoom;
        self.offset = viewport.center() - view.center * view.zoom;
        if t < 1. {
            self.camera = Motion::Moving {
                start,
                from,
                bounds,
            };
        }
        // 底栏在中央画布之前绘制，结束时多刷新一帧才能显示最终百分比。
        ctx.request_repaint();
    }
}
