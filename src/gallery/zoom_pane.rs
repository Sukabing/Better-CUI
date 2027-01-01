//! 对照 1.58.5 桌面 ImagePreview 的 ZoomPane。鼠标滚动和平移在同一个坐标系
//! 顺序执行，不能把一帧内不同中心的滚动相加后套用到最后一个光标位置。
use super::*;
use egui::{Event, MouseWheelUnit, PointerButton};

#[derive(Default)]
pub(super) struct ImagePointer {
    position: Option<Pos2>,
    captured: Option<PointerButton>,
    moved: bool,
}

impl ImagePointer {
    /// 捕获期间即使出了图片边界也继续拖动。记录微小位移，避免低于 egui
    /// 拖动阈值的平移在松开时同时触发遮罩关闭。
    fn move_to(&mut self, pos: Pos2, pan: &mut Vec2) {
        if let Some(last) = self.position.replace(pos)
            && self.captured.is_some()
            && pos != last
        {
            *pan += pos - last;
            self.moved = true;
        }
    }
}

impl Gallery {
    pub(super) fn image_gestures(&mut self, ui: &Ui, viewport: Rect) -> bool {
        if !ui.is_enabled() || egui::Popup::is_any_open(ui.ctx()) {
            self.image_pointer = Default::default();
            return false;
        }
        let hit = viewport.intersect(ui.clip_rect());
        let line = ui.ctx().options(|o| o.input_options.line_scroll_speed);
        let pointer = &mut self.image_pointer;
        ui.input(|input| {
            let mut panned = false;
            for event in &input.events {
                match *event {
                    Event::PointerMoved(pos) => pointer.move_to(pos, &mut self.pan),
                    Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        ..
                    } => {
                        pointer.move_to(pos, &mut self.pan);
                        if pressed
                            && hit.contains(pos)
                            && pointer.captured.is_none()
                            && matches!(button, PointerButton::Primary | PointerButton::Middle)
                        {
                            pointer.captured = Some(button);
                            pointer.moved = false;
                        } else if !pressed && pointer.captured == Some(button) {
                            panned |= pointer.moved;
                            pointer.captured = None;
                            pointer.moved = false;
                        }
                    }
                    Event::PointerGone | Event::WindowFocused(false) => {
                        *pointer = Default::default();
                    }
                    Event::MouseWheel { unit, delta, .. } => {
                        let Some(pos) = pointer
                            .position
                            .or_else(|| input.pointer.hover_pos())
                            .filter(|p| hit.contains(*p))
                        else {
                            continue;
                        };
                        // egui 的向上滚动为正，符号与浏览器 deltaY 相反。行和页在宿主
                        // 没有提供像素量时按本机配置和视口高度折算为逻辑点。
                        let points = delta.y
                            * match unit {
                                MouseWheelUnit::Point => 1.,
                                MouseWheelUnit::Line => line,
                                MouseWheelUnit::Page => viewport.height(),
                            };
                        if !points.is_finite() || points == 0. {
                            continue;
                        }
                        self.actual_size = false;
                        let old = self.zoom;
                        // 保留查看器的安全上下限。小图等倍可能在下限外，首次滚动仍应连续。
                        self.zoom =
                            (old * 1.1_f32.powf(points / 30.)).clamp(old.min(0.2), old.max(24.));
                        let anchor = pos - viewport.center();
                        self.pan = anchor - (anchor - self.pan) * (self.zoom / old);
                    }
                    _ => {}
                }
            }
            // 打开静图时可能没有新的指针事件。保留当前坐标供下帧首个滚轮使用。
            pointer.position = pointer.position.or_else(|| input.pointer.hover_pos());
            panned || pointer.moved
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, MouseWheelSource, RawInput, TouchPhase};

    fn frame(ctx: &Context, gallery: &mut Gallery, events: Vec<Event>) {
        let _ = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 840.))),
                events,
                ..Default::default()
            },
            |ui| {
                assert!(gallery.show(ui, None, None).is_none());
            },
        );
    }

    fn viewer(ctx: &Context) -> Result<Gallery> {
        let mut gallery = Gallery::default();
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(200, 160).write_to(&mut bytes, image::ImageFormat::Png)?;
        gallery.insert(
            ctx,
            "1".into(),
            egui::ColorImage::filled([200, 160], C::BLUE),
            Some(Original::store(bytes.get_ref(), [200, 160])?),
            false,
        );
        gallery.open("1", 0);
        for _ in 0..3 {
            frame(ctx, &mut gallery, vec![]);
        }
        Ok(gallery)
    }

    fn wheel(points: f32) -> Event {
        Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0., points),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        }
    }

    fn press(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    /// 原版 ZoomPane 实测。两次反向滚动抵消倍率但不会抵消不同锚点的平移。
    /// 同一序列分两帧或合在一帧都必须一致，松手后也不能继续漂移。
    #[test]
    fn viewer_zoom_pane_order_and_anchor() -> Result<()> {
        for split in [false, true] {
            let ctx = Context::default();
            let mut g = viewer(&ctx)?;
            let center = g.blit.as_ref().unwrap().clip.center();
            let left = center - vec2(100., 50.);
            let right = center + vec2(100., 50.);
            let mut events = vec![Event::PointerMoved(left), wheel(30.)];
            if split {
                frame(&ctx, &mut g, std::mem::take(&mut events));
                assert!((g.zoom - 1.1).abs() < 0.0001);
                assert!((g.pan - vec2(10., 5.)).length() < 0.001);
            }
            events.extend([Event::PointerMoved(right), wheel(-30.)]);
            frame(&ctx, &mut g, events);
            let expected = vec2(200. / 11., 100. / 11.);
            for _ in 0..5 {
                assert!((g.zoom - 1.).abs() < 0.0001);
                assert!((g.pan - expected).length() < 0.001);
                let displayed = g.blit.as_ref().unwrap().target.center();
                assert!((displayed - center - expected).length() < 0.001);
                frame(&ctx, &mut g, vec![Event::PointerMoved(center)]);
            }
            // 离开 1:1 时沿用当前实际倍率，不能从适应模式重新算起。
            g.actual_size()?;
            frame(&ctx, &mut g, vec![]);
            let scale = g.zoom;
            frame(&ctx, &mut g, vec![wheel(30.), Event::PointerMoved(left)]);
            assert!(!g.actual_size && (g.zoom - scale * 1.1).abs() < 0.0001);
            assert!(g.pan.length() < 0.001);
        }
        Ok(())
    }

    #[test]
    fn viewer_zoom_pane_button_capture() -> Result<()> {
        let ctx = Context::default();
        let mut g = viewer(&ctx)?;
        let center = g.blit.as_ref().unwrap().clip.center();
        for (button, delta, expected) in [
            (PointerButton::Primary, vec2(2., 1.), vec2(2., 1.)),
            (PointerButton::Middle, vec2(3., 4.), vec2(5., 5.)),
            (PointerButton::Secondary, vec2(20., 20.), vec2(5., 5.)),
        ] {
            frame(
                &ctx,
                &mut g,
                vec![Event::PointerMoved(center), press(center, button, true)],
            );
            frame(&ctx, &mut g, vec![Event::PointerMoved(center + delta)]);
            assert_eq!(g.pan, expected);
            frame(&ctx, &mut g, vec![press(center + delta, button, false)]);
            assert!(g.opened && g.pan == expected);
        }
        // 指针进入上方工具栏后不能在那里缩放图片。失焦时系统有可能吞掉松开事件。
        let header = pos2(center.x, 2.);
        frame(&ctx, &mut g, vec![Event::PointerMoved(header), wheel(30.)]);
        assert_eq!(g.zoom, 1.);
        frame(
            &ctx,
            &mut g,
            vec![
                press(center, PointerButton::Middle, true),
                Event::WindowFocused(false),
                Event::PointerMoved(center + vec2(40., 50.)),
            ],
        );
        assert_eq!(g.pan, vec2(5., 5.));
        frame(
            &ctx,
            &mut g,
            vec![
                Event::WindowFocused(true),
                press(center, PointerButton::Middle, false),
            ],
        );
        // 切图/关闭都必须撤销捕获，即使后续没有收到旧按键的松开事件。
        frame(
            &ctx,
            &mut g,
            vec![press(center, PointerButton::Middle, true)],
        );
        g.close();
        g.open("1", 0);
        frame(
            &ctx,
            &mut g,
            vec![Event::PointerMoved(center + vec2(50., 30.))],
        );
        assert_eq!(g.pan, Vec2::ZERO);
        Ok(())
    }
}
