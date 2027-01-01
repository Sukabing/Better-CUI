//! LiteGraph 在按下中键时选定候选插槽，只有点击成立才修改图。
//! 拖动越过阈值后仍由画布的平移逻辑接管，不允许在终点意外替换输入。
use super::*;

pub(super) struct Press {
    idx: usize,
    id: V,
    out: bool,
    slot: usize,
    original: V,
    position: Pos2,
}

impl Press {
    fn hit(layout: &Geometry, graph: &V, origin: Pos2) -> Option<Self> {
        // 节点外侧即使还在插槽的命中框内也不响应。只检查最上层节点，
        // 上层折叠或空白区域不能让点击穿透到下方的连线。
        let idx = layout
            .rects
            .iter()
            .rposition(|r| r.contains(origin) && origin.x < r.right() && origin.y < r.bottom())?;
        let node = &graph["nodes"][idx];
        if collapsed(node) {
            return None;
        }
        // 输入与输出共享 30×20 热区，包括带控件的输入。左键的窄命中区不适用。
        // 两侧重合时原版优先输入，下边界恰落在下一行。
        let port = layout
            .ports
            .iter()
            .filter(|p| {
                let delta = origin - p.at;
                p.idx == Some(idx)
                    && (-15.0..15.0).contains(&delta.x)
                    && (-10.0..10.0).contains(&delta.y)
            })
            .min_by_key(|p| (p.out, p.slot))?;
        let bounds = layout.rects[idx];
        let side = if port.out { "outputs" } else { "inputs" };
        let slots = list(&node[side]);
        let original = slots.get(port.slot)?.clone();
        // 原版先以默认节点宽 140 定位，之后才创建实际宽 75 的 Reroute。
        // 纵向偏移按同侧所有插槽计算，包括带控件但未连接的行。
        let x = if port.out {
            bounds.right() + 30.
        } else {
            bounds.left() - 170.
        };
        let fraction = (port.slot + 1) as f32 / slots.len() as f32;
        let y = origin.y - 80. - 130. * (0.5 - fraction);
        Some(Self {
            idx,
            id: node["id"].clone(),
            out: port.out,
            slot: port.slot,
            original,
            position: pos2(x, y),
        })
    }

    fn finish(self, graph: &V) -> Option<Action> {
        let endpoint = (Some(self.idx), self.slot);
        // 两帧之间可能刷新动态端口或替换文档，绝不向复用的下标写连接。
        if graph["nodes"][self.idx]["id"] != self.id
            || endpoint_port(graph, endpoint, self.out) != &self.original
        {
            return None;
        }
        Some(Action::MiddleReroute(endpoint, self.out, self.position))
    }
}

impl Canvas {
    pub(super) fn middle_port(
        &mut self,
        res: &egui::Response,
        layout: &Geometry,
        graph: &V,
    ) -> Option<Action> {
        let middle = egui::PointerButton::Middle;
        let clicked = res.clicked_by(middle);
        if !clicked && self.middle_press.is_none() && !res.is_pointer_button_down_on() {
            return None;
        }
        if self.drag.is_some()
            || !camera::Navigation::read(&res.ctx).middle_reroute
            || res.ctx.input(|i| {
                !i.focused
                    || i.pointer.primary_down()
                    || i.pointer.secondary_down()
                    || i.key_down(egui::Key::Space)
            })
        {
            self.middle_press = None;
            return None;
        }
        // 快速点击可能在一次 egui 更新中同时按下和松开，仍应使用按下位置。
        if let Some(origin) = res.ctx.input(|i| {
            i.events.iter().rev().find_map(|event| match event {
                egui::Event::PointerButton {
                    button,
                    pressed: true,
                    pos,
                    ..
                } if *button == middle => Some(*pos),
                _ => None,
            })
        }) {
            self.middle_press = Press::hit(layout, graph, self.world(origin));
        }
        if clicked {
            return self.middle_press.take()?.finish(graph);
        }
        if res.drag_started_by(middle) || !res.ctx.input(|i| i.pointer.button_down(middle)) {
            self.middle_press = None;
        }
        None
    }
}
