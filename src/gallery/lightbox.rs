//! 对照原版 MediaLightbox 的侧边翻页和遮罩关闭。按钮使用矢量笔画，避免依赖
//! 字体里的方向图标。交互区域与最后合成的位图不重叠，也不遮挡原生尺寸的像素。
use super::*;

pub(super) struct Sides {
    pub(super) viewport: Rect,
    buttons: Option<[Rect; 2]>,
}

impl Sides {
    /// 窄窗或内容高度不足时仍保留原来的顶部导航，不挤压图像到无法操作。
    pub(super) fn new(area: Rect, enabled: bool) -> Self {
        if !enabled || area.width() < 240. || area.height() < 80. {
            return Self {
                viewport: area,
                buttons: None,
            };
        }
        let center = area.center();
        let buttons = [area.left() + 22., area.right() - 22.]
            .map(|x| Rect::from_center_size(pos2(x, center.y), Vec2::splat(36.)));
        Self {
            viewport: area.shrink2(vec2(44., 0.)),
            buttons: Some(buttons),
        }
    }

    pub(super) fn buttons(&self, ui: &mut Ui, index: usize, length: usize) -> Option<usize> {
        let mut choice = None;
        for (i, rect) in self.buttons?.into_iter().enumerate() {
            let label = ["上一项", "下一项"][i];
            let r = ui.interact(
                rect,
                ui.scope_id().with(("lightbox-nav", i)),
                Sense::click(),
            );
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
            let p = ui.painter();
            let center = rect.center();
            p.circle_filled(
                center,
                18.,
                if r.hovered() || r.has_focus() {
                    BLUE
                } else {
                    C::from_rgb(53, 58, 69)
                },
            );
            let dx = if i == 0 { -1. } else { 1. };
            for dy in [-6., 6.] {
                p.line_segment(
                    [center + vec2(-3. * dx, dy), center + vec2(3. * dx, 0.)],
                    (2., C::WHITE),
                );
            }
            if r.on_hover_text(label).clicked() {
                choice = Some(if i == 0 {
                    (index + length - 1) % length
                } else {
                    (index + 1) % length
                });
            }
        }
        choice
    }

    /// 同时验证按下与松开的命中位置。egui 的 clicked 还负责排除拖动和超时。
    /// 读取有序事件，兼容低刷新率下同一帧内完成的按下和松开。
    pub(super) fn close_on_mask(
        &self,
        ui: &Ui,
        response: &egui::Response,
        image: Rect,
        pressed: &mut bool,
    ) -> bool {
        if egui::Popup::is_any_open(ui.ctx()) {
            *pressed = false;
            return false;
        }
        let mask = |p: Pos2| {
            response.rect.contains(p)
                && !image.intersect(self.viewport).contains(p)
                && !self
                    .buttons
                    .is_some_and(|buttons| buttons.iter().any(|b| b.contains(p)))
        };
        let mut close = false;
        ui.input(|input| {
            for event in &input.events {
                if let egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: down,
                    ..
                } = event
                {
                    if *down {
                        *pressed = mask(*pos);
                    } else {
                        close = *pressed && mask(*pos);
                        *pressed = false;
                    }
                }
            }
        });
        close && response.clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, RawInput};

    fn draw(ctx: &Context, g: &mut Gallery, events: Vec<Event>) -> egui::FullOutput {
        ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 600.))),
                events,
                ..Default::default()
            },
            |ui| {
                assert!(g.show(ui, None, None).is_none());
            },
        )
    }

    /// 从实际绘制的按钮读取中心点。测试不复用布局函数，避免位置与事件一起出错。
    fn arrows(ctx: &Context, g: &mut Gallery) -> Vec<Pos2> {
        for _ in 0..3 {
            let _ = draw(ctx, g, vec![]);
        }
        let frame = draw(ctx, g, vec![]);
        frame
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Circle(c) if c.radius == 18. => Some(c.center),
                _ => None,
            })
            .collect()
    }

    fn gesture(ctx: &Context, g: &mut Gallery, start: Pos2, end: Pos2) {
        let press = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let _ = draw(ctx, g, vec![Event::PointerMoved(start), press(start, true)]);
        let _ = draw(ctx, g, vec![Event::PointerMoved(end), press(end, false)]);
    }

    #[test]
    fn viewer_lightbox_sides_and_mask() -> Result<()> {
        let ctx = Context::default();
        let mut g = Gallery::default();
        let mut buf = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(80, 100).write_to(&mut buf, image::ImageFormat::Png)?;
        for i in 0..3 {
            g.insert(
                &ctx,
                "7".into(),
                egui::ColorImage::filled([80, 100], C::GREEN),
                Some(Original::store(buf.get_ref(), [80, 100])?),
                i != 0,
            );
        }
        g.open("7", 0);
        g.zoom = 5.;
        let points = arrows(&ctx, &mut g);
        assert_eq!(points.len(), 2);
        for &at in &points {
            assert!(!g.blit.as_ref().unwrap().clip.contains(at));
        }
        gesture(&ctx, &mut g, points[0], points[0]);
        assert_eq!((g.index, g.zoom, g.opened), (2, 1., true));
        gesture(&ctx, &mut g, points[1], points[1]);
        assert_eq!((g.index, g.opened), (0, true));
        let target = g.blit.as_ref().unwrap().target;
        let still = target.center();
        gesture(&ctx, &mut g, still, still);
        assert!(g.opened);
        // 横跨边缘仅移动两像素，egui 仍视作单击，必须额外检查按下端。
        let edge = target.right_center();
        gesture(&ctx, &mut g, edge - vec2(1., 0.), edge + vec2(1., 0.));
        assert!(g.opened);
        gesture(&ctx, &mut g, edge + vec2(1., 0.), edge - vec2(1., 0.));
        assert!(g.opened);
        let outside = pos2(points[0].x + 62., points[0].y - 60.);
        gesture(&ctx, &mut g, still, outside);
        assert!(g.opened);
        g.reset_view();
        let _ = draw(&ctx, &mut g, vec![]);
        gesture(&ctx, &mut g, outside, outside);
        assert!(!g.opened && g.blit.is_none());
        g.nodes.get_mut("7").unwrap().truncate(1);
        g.open("7", 0);
        assert!(arrows(&ctx, &mut g).is_empty());
        for size in [vec2(239., 400.), vec2(600., 79.)] {
            let area = Rect::from_min_size(Pos2::ZERO, size);
            let small = Sides::new(area, true);
            assert!(small.buttons.is_none());
            assert_eq!(small.viewport, area);
        }
        Ok(())
    }
}
