//! H / V 只切换指针工具。原版 read_only 的 Ctrl 框选优先于平移，
//! 已选对象的键盘命令仍有效。这里不改文档、历史、后端和参数面板的权限。
use super::*;
use crate::route_view::Mark;
use egui::{Context, CursorIcon, PointerButton, Response};

/// 命中顺序与普通画布一致，避免重叠的节点、分线点、标题被一次点击同时选中。
pub(super) enum Pick {
    Node(usize),
    Point(u64),
    Group(usize),
}

/// 复用当前帧已经计算好的屏幕矩形。分线点存的是世界位置，需要按相机转换。
pub(super) struct Targets<'a> {
    pub nodes: &'a [Rect],
    pub groups: &'a [(usize, Rect, Rect)],
    pub marks: &'a [Mark],
}

impl Canvas {
    /// 和连线显示选项一样，指针工具属于当前窗口。跨标签和切换子图沿用，
    /// 不将本地导航状态写入工作流，也不带到另一个独立窗口。
    pub(crate) fn hand_mode(ctx: &Context) -> bool {
        ctx.data(|d| {
            d.get_temp(egui::Id::unique("canvas_hand_mode"))
                .unwrap_or(false)
        })
    }

    pub(crate) fn set_hand_mode(&mut self, ctx: &Context, hand: bool) {
        if Self::hand_mode(ctx) == hand {
            return;
        }
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique("canvas_hand_mode"), hand));
        // 不沿用前一次的接线、双击提取或手柄捕获。保留节点、框、分线点选区。
        self.suspend();
        self.empty_click = None;
        ctx.request_repaint();
    }

    /// 两种工具共享同一套框选规则。节点相交即选中，分组需整个落入，
    /// 分线点只判断圆心。普通工具还可以继续在空选区中拾取连线。
    pub(super) fn select_rect(&mut self, painter: &Painter, rect: Rect, items: Targets<'_>) {
        painter.rect_filled(rect, 0, BLUE.gamma_multiply(0.14));
        painter.rect_stroke(rect, 0, (1., BLUE), StrokeKind::Inside);
        self.selected = items
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(i, r)| rect.intersects(*r).then_some(i))
            .collect();
        self.points = items
            .marks
            .iter()
            .filter(|m| {
                // 与 LiteGraph isPointInRect 一致。反向拖框时，以圆心为起点
                // 向左或向上拉，圆心恰在右边或下边，不应被一同选中。
                let p = self.screen(m.pos);
                (rect.left()..rect.right()).contains(&p.x)
                    && (rect.top()..rect.bottom()).contains(&p.y)
            })
            .map(|m| m.id)
            .collect();
        self.groups = items
            .groups
            .iter()
            .filter_map(|(i, _, r)| rect.contains_rect(*r).then_some(*i))
            .collect();
    }

    /// 普通工具与手形工具的 Ctrl 单击共用成员切换规则，节点保留选择的先后顺序。
    pub(super) fn toggle_item(&mut self, pick: Pick) {
        match pick {
            Pick::Node(i) if self.selected.contains(&i) => self.selected.retain(|&j| j != i),
            Pick::Node(i) => self.selected.push(i),
            Pick::Group(i) if !self.groups.remove(&i) => {
                self.groups.insert(i);
            }
            Pick::Point(id) if !self.points.remove(&id) => {
                self.points.insert(id);
            }
            _ => {}
        }
    }

    pub(super) fn hand_input(
        &mut self,
        res: &Response,
        p: &Painter,
        pos: Pos2,
        at: Pos2,
        pick: Option<Pick>,
        items: Targets<'_>,
    ) {
        // 以按下时的修饰键决定整次手势。拖动中按下 Ctrl 不应突然框选，
        // 也不能因松开 Ctrl 而移动本来只想选中的对象。
        let primary = PointerButton::Primary;
        if let Some(ctrl) = res.ctx.input(|i| {
            i.events.iter().rev().find_map(|e| match e {
                egui::Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers,
                    ..
                } => Some((modifiers.command || modifiers.ctrl) && !modifiers.alt),
                _ => None,
            })
        }) {
            self.group_press_ctrl = ctrl;
        }
        if res.drag_started() {
            self.drag = Some(if res.drag_started_by(primary) && self.group_press_ctrl {
                Drag::Select(at, false)
            } else {
                Drag::Pan
            });
        }
        if res.clicked_by(primary)
            && self.group_press_ctrl
            && let Some(item) = pick
        {
            self.toggle_item(item);
        }
        match self.drag {
            Some(Drag::Select(start, _)) => {
                self.select_rect(p, Rect::from_two_pos(start, pos), items);
                res.ctx.set_cursor_icon(CursorIcon::Crosshair);
            }
            Some(Drag::Pan) => {
                self.offset += res.drag_delta();
                res.ctx.set_cursor_icon(CursorIcon::Grabbing);
            }
            _ if res.hovered() => res.ctx.set_cursor_icon(CursorIcon::Grab),
            _ => {}
        }
        if self.drag.is_some() || res.clicked() {
            res.ctx.request_repaint();
        }
        if res.drag_stopped() || !res.ctx.input(|i| i.focused && i.pointer.any_down()) {
            self.drag = None;
            self.group_press_ctrl = false;
        }
    }
}
