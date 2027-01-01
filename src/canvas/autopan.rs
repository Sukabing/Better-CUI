//! LiteGraph 1.58.5 在距离画布边沿 50 个 CSS 像素内线性加速。这里返回
//! 逻辑屏幕位移，偏移量直接使用，文档移动由调用者按当前倍率换回世界坐标。
use egui::{Context, Id, Key, PointerButton, Pos2, Rect, Response, Vec2, vec2};
use std::time::Duration;

pub(crate) fn speed(ctx: &Context) -> u16 {
    ctx.data(|d| {
        d.get_temp(Id::unique("Comfy.Graph.AutoPanSpeed"))
            .unwrap_or(15)
    })
}

pub(crate) fn set_speed(ctx: &Context, speed: u16) {
    ctx.data_mut(|d| d.insert_temp(Id::unique("Comfy.Graph.AutoPanSpeed"), speed.min(30)));
    ctx.request_repaint();
}

/// 画布极窄时两边的作用区可能重叠。先处理界外，再按原版顺序优先左边或上边。
fn axis(pos: f32, min: f32, max: f32) -> f32 {
    const EDGE: f32 = 50.;
    if pos < min {
        -1.
    } else if pos > max {
        1.
    } else if pos - min < EDGE {
        (pos - min) / EDGE - 1.
    } else {
        (1. - (max - pos) / EDGE).max(0.)
    }
}

/// 原版按 requestAnimationFrame 步进。CPU 窗口可能每秒重绘数百次，使用
/// 60 Hz 基准，避免帧率、窗口遮挡、暂停或机器休眠引起速度突变和长距离补跑。
#[derive(Default)]
pub(crate) struct Clock {
    due: Option<f64>,
}

impl Clock {
    pub(super) fn reset(&mut self) {
        self.due = None;
    }

    fn advance(&mut self, now: f64) -> bool {
        const STEP: f64 = 1. / 60.;
        let due = self.due.get_or_insert(now + STEP);
        if now < *due {
            return false;
        }
        *due = if now - *due >= STEP {
            now + STEP
        } else {
            *due + STEP
        };
        true
    }

    /// 只有已捕获的拖动可唤醒下一次边沿滚动。主键松开、空格平移、失焦或
    /// 指针回到内部时立即停表，避免释放帧再次改写命中目标。
    pub(super) fn tick(&mut self, res: &Response, viewport: Rect, pos: Pos2) -> Vec2 {
        let ctx = &res.ctx;
        let active = res.dragged_by(PointerButton::Primary)
            && ctx.input(|i| {
                i.focused
                    && !i.key_down(Key::Space)
                    && i.pointer.latest_pos().is_some()
                    && !i.key_pressed(Key::Escape)
            });
        if !active {
            self.reset();
            return Vec2::ZERO;
        }
        self.hover(ctx, viewport, pos)
    }

    /// 跟随光标添加节点时不需要按住鼠标，与普通拖动共用边界和计时规则。
    pub(crate) fn hover(&mut self, ctx: &Context, viewport: Rect, pos: Pos2) -> Vec2 {
        if !pos.is_finite() || !viewport.is_positive() {
            self.reset();
            return Vec2::ZERO;
        }
        let pan = vec2(
            axis(pos.x, viewport.left(), viewport.right()),
            axis(pos.y, viewport.top(), viewport.bottom()),
        ) * f32::from(speed(ctx));
        if pan == Vec2::ZERO {
            self.reset();
            return Vec2::ZERO;
        }
        let now = ctx.input(|i| i.time);
        if self.advance(now) {
            // 指针位移可能抵消平移，此时没有文档动作，仍须绘制新的视口。
            ctx.request_repaint();
            pan
        } else {
            ctx.request_repaint_after(Duration::from_secs_f64(self.due.unwrap() - now));
            Vec2::ZERO
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{Action, Canvas, Drag, Geometry, LinkStart};
    use crate::graph::parse;
    use egui::{Event, RawInput, pos2};
    use serde_json::Value;

    #[test]
    fn boundaries_and_clock() {
        let ctx = Context::default();
        assert_eq!(speed(&ctx), 15);
        set_speed(&ctx, u16::MAX);
        assert_eq!(speed(&ctx), 30);
        for (point, fraction) in [
            (9., -1.),
            (10., -1.),
            (35., -0.5),
            (60., 0.),
            (260., 0.),
            (285., 0.5),
            (310., 1.),
            (311., 1.),
        ] {
            assert_eq!(axis(point, 10., 310.), fraction);
        }
        assert_eq!(axis(45., 0., 65.), 45. / 50. - 1.);
        let mut clock = Clock::default();
        assert!(!clock.advance(0.));
        assert!(!clock.advance(0.01));
        assert!(clock.advance(0.017));
        assert!(!clock.advance(0.017));
        assert!(clock.advance(90.));
        assert!(!clock.advance(90.001));
        clock.reset();
        assert!(!clock.advance(93.));
    }

    fn mouse(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }
    }

    /// 原始输入走真实的拖动阈值和命中路径，时间由测试提供，不依赖电脑帧率。
    #[test]
    fn held_at_edge_moves_selection_or_wire_anchor() {
        // 原版 Edge 在 1 倍、距边缘 10 像素时每步平移 12 像素；
        // 另测两端倍率与线头，屏幕位移相同，世界坐标须按倍率折算。
        for (wire, zoom, distance, pixels) in [
            (false, 1., 10., 12.),
            (false, 0.5, 25., 7.5),
            (false, 2., 25., 7.5),
            (true, 1., 10., 12.),
        ] {
            let ctx = Context::default();
            let mut canvas = Canvas {
                zoom,
                offset: vec2(150., 160.),
                fit: false,
                ..Default::default()
            };
            let graph = parse(crate::SAMPLE).unwrap();
            let layout = Geometry::new(&graph, &Value::Null, &[]);
            let gallery = Default::default();
            let frame = |canvas: &mut Canvas, time, events| {
                let mut actions = vec![];
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 700.))),
                    time: Some(time),
                    events,
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    actions = canvas.show(
                        ui,
                        &graph,
                        &layout,
                        (&Value::Null, false),
                        &gallery,
                        ("", 0.),
                    );
                })
                .textures_delta
                .clear();
                actions
            };
            frame(&mut canvas, 0., vec![]);
            let start = canvas.screen(if wire {
                layout
                    .ports
                    .iter()
                    .find(|port| port.idx == Some(0) && port.out)
                    .unwrap()
                    .at
            } else {
                pos2(75., -15.)
            });
            let edge = canvas.viewport.right_center() - vec2(distance, 0.);
            let before = canvas.offset;
            frame(
                &mut canvas,
                0.01,
                vec![Event::PointerMoved(start), mouse(start, true)],
            );
            frame(&mut canvas, 0.02, vec![Event::PointerMoved(edge)]);
            assert_eq!(canvas.offset, before);
            let actions = frame(&mut canvas, 0.04, vec![]);
            let travel = vec2(pixels, 0.);
            assert_eq!(canvas.offset, before - travel);
            if wire {
                assert!(actions.is_empty());
                assert!(
                    matches!(canvas.drag, Some(Drag::Wire(LinkStart::Output(_), origin)) if origin == start - travel)
                );
            } else {
                assert!(
                    matches!(actions.as_slice(), [Action::Move(delta)] if *delta == travel / zoom)
                );
            }
            set_speed(&ctx, 0);
            frame(&mut canvas, 0.07, vec![]);
            set_speed(&ctx, 15);
            frame(&mut canvas, 0.08, vec![]);
            frame(&mut canvas, 0.12, vec![mouse(edge, false)]);
            frame(&mut canvas, 1., vec![]);
            assert!(canvas.drag.is_none());
            assert_eq!(canvas.offset, before - travel);
        }
    }
}
