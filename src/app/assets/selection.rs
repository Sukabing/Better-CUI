//! 选择锚点使用 items 的稳定下标。索引翻页只追加或更换任务封面，
//! 搜索与排序只改 view，重新请求首页才丢弃全部下标。
use super::*;
use egui::{Modifiers, Rect};

#[derive(Default)]
pub(super) struct Selection {
    pub(super) selected: BTreeSet<usize>,
    anchor: Option<usize>,
    pub(super) panel: Option<Rect>,
    marquee: Option<Marquee>,
}

struct Marquee {
    from: Pos2,
    base: BTreeSet<usize>,
    subtract: bool,
    active: bool,
}

fn command(m: Modifiers) -> bool {
    m.command || m.ctrl || m.mac_cmd
}

impl Selection {
    /// 筛选排除的素材不能留在选区中。仍可见的锚点按新顺序定位。
    pub(super) fn reconcile(&mut self, view: &[usize]) {
        self.marquee = None;
        if self.selected.is_empty() {
            self.anchor = None;
            return;
        }
        let visible: BTreeSet<_> = view.iter().copied().collect();
        self.selected.retain(|i| visible.contains(i));
        if self.selected.is_empty() || self.anchor.is_some_and(|i| !visible.contains(&i)) {
            self.anchor = None;
        }
    }

    fn select(&mut self, view: &[usize], index: usize, m: Modifiers) {
        if m.shift
            && let Some(anchor) = self.anchor
            && let Some(a) = view.iter().position(|i| *i == anchor)
            && let Some(b) = view.iter().position(|i| *i == index)
        {
            self.selected = view[a.min(b)..=a.max(b)].iter().copied().collect();
            return;
        }
        if command(m) {
            if !self.selected.remove(&index) {
                self.selected.insert(index);
            }
        } else {
            self.selected = BTreeSet::from([index]);
        }
        self.anchor = Some(index);
    }

    pub(super) fn can_drag(&self, ui: &Ui) -> bool {
        self.marquee.is_none() && !ui.input(|i| command(i.modifiers))
    }

    /// 单击选择，双击或单击右上角直接查看。修饰键选择优先于查看动作。
    pub(super) fn card(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        view: &[usize],
        index: usize,
    ) -> bool {
        let rect = response.rect;
        let painter = ui.painter();
        let badge = Rect::from_min_size(rect.right_top() + vec2(-46., 4.), vec2(42., 20.));
        if self.selected.contains(&index) {
            painter.rect_stroke(
                rect,
                5.,
                (2., C::from_rgb(88, 177, 255)),
                egui::StrokeKind::Inside,
            );
        }
        if response.hovered() || self.selected.contains(&index) {
            painter.rect_filled(badge, 3., C::from_black_alpha(202));
            painter.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                "查看",
                egui::FontId::proportional(12.),
                C::WHITE,
            );
        }
        if !response.clicked() || self.marquee.as_ref().is_some_and(|m| m.active) {
            return false;
        }
        let mods = ui.input(|i| i.modifiers);
        if !command(mods)
            && !mods.shift
            && ((self.selected.contains(&index)
                && (response.double_clicked() || response.triple_clicked()))
                || response
                    .interact_pointer_pos()
                    .is_some_and(|p| badge.contains(p)))
        {
            return true;
        }
        self.select(view, index, mods);
        false
    }

    /// 框选始终相对按下时的选集重算，缩回鼠标时撤回临时命中。
    /// Ctrl/Meta 可以从卡片开始框选；无修饰键时只允许从卡片间隙开始。
    pub(super) fn region(&mut self, ui: &Ui, area: Rect, cards: &[(usize, Rect)], view: &[usize]) {
        let (pressed, down, released, pos, mods) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
                i.pointer.interact_pos(),
                i.modifiers,
            )
        });
        if !down && !released {
            self.marquee = None;
            return;
        }
        let Some(pos) = pos else {
            self.marquee = None;
            return;
        };
        let blank = !cards.iter().any(|(_, r)| r.contains(pos));
        if pressed
            && area.contains(pos)
            && (blank || command(mods))
            && !egui::Popup::is_any_open(ui.ctx())
        {
            self.marquee = Some(Marquee {
                from: pos,
                base: if command(mods) || mods.shift {
                    self.selected.clone()
                } else {
                    BTreeSet::new()
                },
                subtract: command(mods) && mods.shift,
                active: false,
            });
        }
        let Some(m) = &mut self.marquee else {
            return;
        };
        m.active |= m.from.distance(pos) >= 4.;
        if m.active {
            let rect = Rect::from_two_pos(m.from, area.clamp(pos));
            self.selected.clone_from(&m.base);
            for &(index, r) in cards {
                if r.intersects(rect) {
                    if m.subtract {
                        self.selected.remove(&index);
                    } else {
                        self.selected.insert(index);
                    }
                }
            }
            self.anchor = view
                .iter()
                .rev()
                .find(|i| self.selected.contains(*i))
                .copied();
            let painter = ui.painter().with_clip_rect(area);
            painter.rect_filled(rect, 0., C::from_rgba_unmultiplied(88, 177, 255, 40));
            painter.rect_stroke(
                rect,
                0.,
                (1., C::from_rgb(88, 177, 255)),
                egui::StrokeKind::Inside,
            );
        } else if released && blank && area.contains(pos) {
            self.selected.clear();
            self.anchor = None;
        }
        if released {
            self.marquee = None;
        }
    }
}

impl App {
    /// 快捷键先于面板布局运行。使用上一帧面板边界，不抢走文本选择或画布全选。
    pub(in crate::app) fn asset_select_all(&mut self, ctx: &egui::Context) -> bool {
        if !self.canvas_clipboard(ctx) || egui::Popup::is_any_open(ctx) {
            return false;
        }
        let Some(shelf) = &mut self.assets else {
            return false;
        };
        let Some(panel) = shelf.selection.panel else {
            return false;
        };
        if !ctx.input(|i| i.pointer.hover_pos().is_some_and(|p| panel.contains(p))) {
            return false;
        }
        shelf.selection.selected = shelf.view.iter().copied().collect();
        shelf.selection.anchor = shelf.view.last().copied();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_ids_follow_filter_and_shift_anchor() {
        let mut s = Selection::default();
        let order = [2, 0, 4, 1, 3];
        s.select(&order, 0, Modifiers::NONE);
        s.select(&order, 3, Modifiers::CTRL);
        assert_eq!(s.selected, BTreeSet::from([0, 3]));
        s.select(&order, 4, Modifiers::SHIFT);
        assert_eq!(s.selected, BTreeSet::from([4, 1, 3]));
        s.select(&order, 1, Modifiers::SHIFT);
        assert_eq!(s.selected, BTreeSet::from([1, 3]));
        s.select(&order, 1, Modifiers::COMMAND);
        assert_eq!(s.selected, BTreeSet::from([3]));
        s.reconcile(&[1, 2]);
        assert!(s.selected.is_empty() && s.anchor.is_none());
    }

    /// 用文本卡片走正式侧栏与快捷键路径，避免缩略图获取导致网络请求。
    #[test]
    fn asset_select_all_and_subtractive_marquee_leave_canvas_untouched() -> Result<()> {
        use crate::app::tests::{text_control, tick};
        use egui::{Context, Event as Input, PointerButton};
        let ctx = Context::default();
        let mut app = App::new(parse(crate::SAMPLE)?, None, "http://127.0.0.1:18236".into());
        let original = app.doc.clone();
        let mut shelf = Shelf {
            inputs: true,
            items: ["a1.txt", "b2.txt", "c3.txt"]
                .iter()
                .enumerate()
                .map(|(i, s)| Item::input(&app.base, s, i).unwrap())
                .collect(),
            order: Order::Az,
            ..Default::default()
        };
        shelf.filter();
        app.assets = Some(shelf);
        for _ in 0..3 {
            tick(&ctx, &mut app, vec![]);
        }
        let a = text_control(&ctx, &mut app, "a1.txt", 0.);
        let b = text_control(&ctx, &mut app, "b2.txt", 0.);
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let send = |app: &mut App, modifiers, mut events: Vec<Input>| {
            events.insert(0, Input::ModifiersChanged(modifiers));
            tick(&ctx, app, events);
        };
        for pressed in [true, false] {
            send(
                &mut app,
                ctrl,
                vec![
                    Input::PointerMoved(a),
                    Input::Key {
                        key: Key::A,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: ctrl,
                    },
                ],
            );
        }
        assert_eq!(app.assets.as_ref().unwrap().selection.selected.len(), 3);
        let flags = ctrl | Modifiers::SHIFT;
        let button = |pos, pressed| Input::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: flags,
        };
        send(
            &mut app,
            flags,
            vec![Input::PointerMoved(a), button(a, true)],
        );
        send(&mut app, flags, vec![Input::PointerMoved(b)]);
        send(&mut app, flags, vec![button(b, false)]);
        let shelf = app.assets.as_ref().unwrap();
        assert_eq!(shelf.selection.selected, BTreeSet::from([2]));
        assert!(app.canvas.selected.is_empty() && app.jobs.viewer.is_none());
        assert!(
            app.doc == original
                && app.undo.is_empty()
                && shelf.drag.is_none()
                && shelf.placement.is_none()
        );
        Ok(())
    }
}
