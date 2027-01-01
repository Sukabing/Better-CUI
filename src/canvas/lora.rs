//! 画布右端的模型与 CLIP 权重。点击区域使用与绘制相同的缩放与裁剪范围。
use super::*;
use extensions::{Weight, number, split_weight};

/// rgthree 只在画布显示摘要，点击后在属性面板操作完整列表。
pub(super) fn power_summary(p: &Painter, n: &V, meta: &V, area: Rect, z: f32) {
    if z < 0.4 {
        return;
    }
    let line = |i: usize| {
        Rect::from_min_size(
            area.min + vec2(0., i as f32 * 23. * z),
            vec2(area.width(), 21. * z),
        )
    };
    let Ok(layout) = extensions::power_lora::Layout::read(n, meta) else {
        widget_line(p, line(0), z, "LoRA", "格式不兼容 · 只读".into(), None);
        return;
    };
    let values = &n["widgets_values"];
    let enabled = layout
        .rows
        .iter()
        .filter(|&&i| values[i]["on"] == true)
        .count();
    let count = layout.rows.len();
    widget_line(
        p,
        line(0),
        z,
        &format!("LoRA · {enabled}/{count}"),
        "点击编辑".into(),
        None,
    );
    for (pos, i) in layout.rows.into_iter().enumerate() {
        let rect = line(pos + 1);
        if rect.bottom() > area.bottom() {
            break;
        }
        let row = &values[i];
        let active = row["on"] == true;
        let name = text(&row["lora"]);
        let strength = if !active {
            "已禁用".into()
        } else if layout.dual {
            format!(
                "{} / {}",
                row["strength"],
                row["strengthTwo"].as_f64().unwrap_or(1.)
            )
        } else {
            key(&row["strength"])
        };
        p.rect_filled(rect, 3., BG);
        widget_line(
            p,
            rect,
            z,
            if name.is_empty() { "未命名" } else { name },
            strength,
            Some(if active { EXECUTION_FILL } else { DIM }),
        );
    }
}

fn step(ctx: &egui::Context) -> f64 {
    ctx.data(|d| d.get_temp::<f64>(egui::Id::unique("lm-arrow-step")))
        .unwrap_or(0.05)
}

/// 保持界面偏好独立于可移植的工作流，避免仅调整步长就产生文档修改。
pub fn sensitivity(ui: &mut Ui) {
    let mut value = step(ui.ctx());
    ui.horizontal(|ui| {
        ui.label("箭头步长");
        if ui
            .add(
                egui::Slider::new(&mut value, 0.01..=0.10)
                    .step_by(0.01)
                    .fixed_decimals(2),
            )
            .on_hover_text(
                "本次会话内生效。画布上的 C 按钮展开独立 CLIP 权重，收起时重新与模型同步。",
            )
            .changed()
        {
            ui.ctx()
                .data_mut(|d| d.insert_temp(egui::Id::unique("lm-arrow-step"), value));
        }
    });
}

/// 返回右侧预留的世界宽度和当前指针命中的动作。缩小到难以点击时退回只读摘要，
/// 仍然允许点行名打开完整的编辑列表。
pub(super) fn controls(
    p: &Painter,
    row: Rect,
    item: &V,
    z: f32,
    pointer: Option<Pos2>,
    preview: Option<(f64, f64)>,
) -> (f32, Option<Weight>) {
    let model = number(&item["strength"]).unwrap_or(1.);
    let clip = number(&item["clipStrength"]).unwrap_or(model);
    let (model, clip) = preview.unwrap_or((model, clip));
    let split = split_weight(item);
    let width = if split { 196. } else { 112. };
    if z < 0.55 || row.width() < (width + 74.) * z {
        let w = if split {
            format!("{model:.2} / {clip:.2}")
        } else {
            format!("{model:.2}")
        };
        label(
            p,
            row.right_center() - vec2(8. * z, 0.),
            &w,
            12. * z,
            BLUE,
            true,
        );
        return (if split { 100. } else { 56. }, None);
    }
    let gold = C::from_rgb(246, 191, 112);
    let center = row.right_center();
    let mut hit = None;
    let mut button = |r: Rect, edit: Weight| {
        if pointer.is_some_and(|pt| r.contains(pt) && p.clip_rect().contains(pt)) {
            p.rect_filled(r, 3, C::from_rgb(66, 82, 106));
            p.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            hit = Some(edit);
        }
    };
    let switch = Rect::from_center_size(center - vec2((width - 13.) * z, 0.), vec2(22., 22.) * z);
    p.rect_filled(
        switch,
        3,
        if split {
            C::from_rgb(75, 55, 36)
        } else {
            C::from_rgb(43, 48, 61)
        },
    );
    button(switch, Weight::Expand);
    p.text(
        switch.center(),
        Align2::CENTER_CENTER,
        "C",
        zoom_font(12. * z, p.pixels_per_point()),
        if split { gold } else { DIM },
    );
    for (is_clip, value, offset, color) in [
        (false, model, if split { 128. } else { 44. }, BLUE),
        (true, clip, 44., gold),
    ] {
        if is_clip && !split {
            break;
        }
        let cell = Rect::from_center_size(center - vec2(offset * z, 0.), vec2(81., 22.) * z);
        p.rect_filled(cell, 3, C::from_rgb(21, 25, 33));
        for dir in [-1., 1.] {
            let at = cell.center() + vec2(dir * 31.5 * z, 0.);
            let arrow = Rect::from_center_size(at, vec2(18., 22.) * z);
            let delta = dir as f64 * step(p.ctx());
            button(
                arrow,
                if is_clip {
                    Weight::Clip(delta)
                } else {
                    Weight::Model(delta)
                },
            );
            p.add(egui::Shape::convex_polygon(
                vec![
                    at + vec2(3. * dir, 0.) * z,
                    at + vec2(-2. * dir, -4.) * z,
                    at + vec2(-2. * dir, 4.) * z,
                ],
                color,
                egui::Stroke::NONE,
            ));
        }
        let digits = cell.shrink2(vec2(17. * z, 0.));
        p.with_clip_rect(p.clip_rect().intersect(digits)).text(
            cell.center(),
            Align2::CENTER_CENTER,
            format!("{value:.2}"),
            zoom_font(12. * z, p.pixels_per_point()),
            color,
        );
    }
    (width, hit)
}

use extensions::list_edit::Edit;

/// 只保存按下点和可见行的几何信息。整段手势中工作流保持不变，
/// 松手时按起始位置计算一次结果，Esc、失焦、切换文档可直接取消。
#[derive(Clone, Copy)]
pub(super) enum Part {
    Model(usize),
    Clip(usize),
    Scale,
    Move(usize),
    Block,
}

#[derive(Clone, Copy)]
pub(super) struct Hold {
    pub index: usize,
    pub part: Part,
    pub origin: Pos2,
    pub top: f32,
    pub first: usize,
    pub visible: usize,
    pub z: f32,
}

impl Hold {
    pub fn edit(self, pos: Pos2) -> Option<Edit> {
        let dx = f64::from(pos.x - self.origin.x);
        match self.part {
            Part::Move(row) => {
                // 落在一行的中心上方插在该行之前，下方插在其后。
                let gap = (((pos.y - self.top) / self.z - 42.5) / 31.).floor() + 1.;
                let before = self.first + (gap as usize).min(self.visible);
                (before != row && before != row + 1).then_some(Edit::Move { row, before })
            }
            _ if dx.abs() <= 3. => None,
            Part::Scale => Some(Edit::Scale(dx)),
            Part::Model(row) | Part::Clip(row) => Some(Edit::Single {
                row,
                clip: matches!(self.part, Part::Clip(_)),
                dx,
            }),
            Part::Block => None,
        }
    }
}

/// 记住每个节点最上方的行号。只绘制完整行，避免最底下的半行按钮误导点击。
pub(super) fn capacity(area: Rect, z: f32) -> usize {
    (((area.height() / z - 25.) / 31. + 0.0001).floor()) as usize
}

pub(super) fn handle(p: &Painter, row: Rect, z: f32, active: bool) {
    let color = if active {
        BLUE
    } else {
        C::from_rgb(121, 133, 154)
    };
    for dx in [34., 39.] {
        for dy in [-5., 0., 5.] {
            p.circle_filled(row.left_center() + vec2(dx, dy) * z, 1.35 * z, color);
        }
    }
}

/// 滚轮只在行超过可用空间时截获。标题区域留给画布缩放。
impl Canvas {
    pub(super) fn scroll_loras(
        &mut self,
        n: &V,
        rect: Rect,
        pos: Pos2,
        events: &[(f32, egui::Modifiers)],
    ) -> bool {
        let z = self.zoom;
        let pins = list(&n["inputs"])
            .iter()
            .filter(|port| !port["widget"].is_object())
            .count()
            .max(list(&n["outputs"]).len());
        let area = Rect::from_min_max(
            rect.min + vec2(10., 39. + pins as f32 * 22.) * z,
            rect.max - Vec2::splat(10. * z),
        );
        let count = capacity(area, z);
        if count == 0 || !area.contains(pos) || pos.y < area.top() + 24. * z {
            return false;
        }
        let Some(keys) = extensions::keys(n) else {
            return false;
        };
        let limit = extensions::rows(&n["widgets_values"], &keys)
            .len()
            .saturating_sub(count);
        if limit == 0 {
            return false;
        }
        let first = self.lora_scroll.entry(key(&n["id"])).or_default();
        *first = (*first).min(limit);
        for (dy, _) in events {
            *first = first
                .saturating_add_signed(if *dy < 0. { 1 } else { -1 })
                .min(limit);
        }
        true
    }
}

#[derive(Default)]
pub(super) struct Hit {
    pub hold: Option<Hold>,
    pub all: bool,
    pub toggle: Option<usize>,
    pub weight: Option<(usize, Weight)>,
    pub handle: bool,
}

pub(super) struct List<'a> {
    pub index: usize,
    pub area: Rect,
    pub z: f32,
    pub first: usize,
    pub items: &'a [V],
}
impl List<'_> {
    /// 绘制、命中与拖动预览以同一份可见行范围为准，缩小节点后也能按原列表序号操作。
    pub fn draw(&self, p: &Painter, at: Option<Pos2>, preview: Option<Edit>) -> Hit {
        let Self {
            index,
            area,
            z,
            first,
            items,
        } = *self;
        let at = at.filter(|pt| p.clip_rect().contains(*pt));
        let mut hit = Hit::default();
        let visible = capacity(area, z).min(items.len());
        let limit = items.len() - visible;
        let first = first.min(limit);
        let enabled = items.iter().filter(|r| r["active"] == true).count();
        let hold = |part, origin| Hold {
            index,
            part,
            origin,
            top: area.top(),
            first,
            visible,
            z,
        };
        let header = Rect::from_min_size(area.min, vec2(area.width(), 24. * z));
        p.rect_filled(header, 4, C::from_rgb(44, 64, 89));
        let green = C::from_rgb(98, 215, 168);
        let off = C::from_rgb(88, 96, 111);
        let dot = header.left_center() + vec2(14. * z, 0.);
        let active = enabled > 0 && enabled == items.len();
        p.circle_filled(dot, 5. * z, if active { green } else { off });
        if !active && enabled > 0 {
            p.line_segment(
                [dot - vec2(3. * z, 0.), dot + vec2(3. * z, 0.)],
                (2. * z, green),
            );
        }
        let width = area.width() / z;
        let title = if width >= 244. {
            format!("LoRA   {enabled} / {} 已启用", items.len())
        } else {
            format!("{enabled} / {}", items.len())
        };
        label(p, dot + vec2(14. * z, 0.), &title, 12. * z, FG, false);
        if width >= 244. && z >= 0.55 {
            let end = header.right_center() - vec2(79. * z, 0.);
            if let Some(Edit::Scale(dx)) = preview {
                let hint = format!("×{:.2}", (1. + dx * 0.0005).clamp(0.01, 3.));
                label(p, end, &hint, 12. * z, FG, true);
            } else {
                // 不能依赖系统字体包含双向箭头字形，直接绘制保证不同语言环境下可识别。
                let center = end - vec2(9. * z, 0.);
                let stroke = (1.35 * z, BLUE);
                for dir in [-1., 1.] {
                    let tip = center + vec2(dir * 8., 0.) * z;
                    p.line_segment([center, tip], stroke);
                    for dy in [-3., 3.] {
                        p.line_segment([tip, tip + vec2(-4. * dir, dy) * z], stroke);
                    }
                }
            }
        }
        if width >= 150. {
            label(
                p,
                header.right_center() - vec2(8. * z, 0.),
                "编辑列表",
                12. * z,
                BLUE,
                true,
            );
        }
        if z >= 0.55
            && !items.is_empty()
            && let Some(pt) = at.filter(|pt| header.contains(*pt))
        {
            hit.all = pt.x < header.left() + 27. * z;
            let scale = !hit.all && pt.x < header.right() - 68. * z;
            hit.hold = Some(hold(if scale { Part::Scale } else { Part::Block }, pt));
            p.ctx().set_cursor_icon(if scale {
                egui::CursorIcon::ResizeHorizontal
            } else {
                egui::CursorIcon::PointingHand
            });
        }
        for (i, item) in items.iter().enumerate().skip(first).take(visible) {
            let row = Rect::from_min_size(
                area.min + vec2(0., 29. + 31. * (i - first) as f32) * z,
                vec2(area.width(), 27. * z),
            );
            let pointer = at.filter(|pt| row.contains(*pt));
            let moving = matches!(preview, Some(Edit::Move { row, .. }) if row == i);
            p.rect_filled(
                row,
                4,
                if moving {
                    C::from_rgb(45, 66, 94)
                } else if pointer.is_some() {
                    C::from_rgb(42, 51, 66)
                } else {
                    C::from_rgb(28, 31, 39)
                },
            );
            let on = item["active"] == true;
            let dot = row.left_center() + vec2(14. * z, 0.);
            p.circle_filled(dot, 5. * z, if on { green } else { off });
            let grips = z >= 0.55 && width >= 175.;
            if grips {
                handle(p, row, z, moving);
            }
            let weights = preview.and_then(|edit| edit.weights(i, item));
            let (right, edit) = controls(p, row, item, z, pointer, weights);
            if let Some(pt) = pointer {
                let x = (pt.x - row.left()) / z;
                let end = (row.right() - pt.x) / z;
                let toggle_width = if grips { 26. } else { 32. };
                let part = if x < toggle_width {
                    hit.toggle = Some(i);
                    Part::Block
                } else if grips && x < 48. {
                    hit.handle = true;
                    Part::Move(i)
                } else if let Some(edit) = edit {
                    hit.weight = Some((i, edit));
                    Part::Block
                } else if z < 0.55 {
                    Part::Block
                } else if right == 196. && end < 86. {
                    Part::Clip(i)
                } else {
                    Part::Model(i)
                };
                if z >= 0.55 {
                    hit.hold = Some(hold(part, pt));
                    p.ctx().set_cursor_icon(match part {
                        Part::Move(_) => egui::CursorIcon::Grab,
                        Part::Block => egui::CursorIcon::PointingHand,
                        _ => egui::CursorIcon::ResizeHorizontal,
                    });
                }
            }
            let name_clip = p.with_clip_rect(
                p.clip_rect()
                    .intersect(Rect::from_min_max(row.min, row.max - vec2(right * z, 0.))),
            );
            label(
                &name_clip,
                row.left_center() + vec2(if grips { 49. } else { 29. }, 0.) * z,
                text(&item["name"]),
                12. * z,
                if on { FG } else { DIM },
                false,
            );
        }
        if limit > 0 && visible > 0 {
            let step = (visible as f32 * 31. - 4.) * z / items.len() as f32;
            let rail = Rect::from_min_size(
                area.right_top() + vec2(2. * z, 29. * z + first as f32 * step),
                vec2(4. * z, visible as f32 * step),
            );
            p.rect_filled(rail, 2, BLUE);
        }
        if let Some(Edit::Move { before, .. }) = preview {
            let y = area.top() + (27. + 31. * before.saturating_sub(first).min(visible) as f32) * z;
            p.line_segment(
                [pos2(area.left(), y), pos2(area.right(), y)],
                (2. * z, BLUE),
            );
        }
        hit
    }
}
