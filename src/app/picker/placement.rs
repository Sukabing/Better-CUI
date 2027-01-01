//! 节点搜索的放置阶段。Enter 时完成一次建图与接线，随后只改变位置。
//! 跟随状态不写入工作流，不能让确认或取消的鼠标事件穿透到下方节点。
use super::*;
use egui::{Context, Event, Id, PointerButton, Rect};

mod size;

/// 结果预览与最终落点必须采用同一份尺寸，不能修改从文件读取的已有节点。
pub(super) fn fit_search_node(node: &mut V, meta: &V) {
    size::fit_search_node(node, meta);
}

const FOLLOW: &str = "Comfy.NodeSearchBoxImpl.FollowCursor";
const PREVIEW: &str = "Comfy.NodeSearchBoxImpl.NodePreview";

pub(in crate::app) fn follow(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(Id::unique(FOLLOW)).unwrap_or(true))
}
pub(in crate::app) fn set_follow(ctx: &Context, enabled: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::unique(FOLLOW), enabled));
}
pub(in crate::app) fn preview_enabled(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(Id::unique(PREVIEW)).unwrap_or(true))
}
pub(in crate::app) fn set_preview(ctx: &Context, enabled: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::unique(PREVIEW), enabled));
}

pub(in crate::app) struct Placement {
    index: usize,
    id: V,
    offset: egui::Vec2,
    moved: Vec<V>,
    redo: Vec<V>,
    trimmed: Option<V>,
    reused_checkpoint: bool,
    pointer: Option<Pos2>,
    frozen: bool,
    pan: crate::canvas::autopan::Clock,
}

impl Picker {
    pub(super) fn accept(&self, app: &mut App, ctx: &Context) -> Result<()> {
        let entry = &self.entries.as_ref().context("节点目录尚未加载")?[self.matches[self.row]];
        let connection = self
            .source
            .as_ref()
            .zip(entry.port)
            .map(|(s, slot)| (s.start, slot));
        if let Some(state) = &self.release
            && let Some((start, _)) = connection
        {
            state.validate(app.g(), start)?;
        }
        let following = follow(ctx);
        // 跟随时节点在选择锚点上水平居中，正文向下偏移 10 个世界单位。
        // 关闭后直接把左上角放在锚点，保留选区。
        let mut node = entry.create(&app.catalog, self.at);
        fit_search_node(&mut node, &app.catalog[&entry.class]);
        let width = pair(&node["size"])[0];
        let offset = if following {
            vec2(-width * 0.5, 10.)
        } else {
            egui::Vec2::ZERO
        };
        let at = self.at + offset;
        node["pos"] = json!([at.x, at.y]);
        // 取消纯新增应恢复原来的重做分支。满 48 步时也保存将被挤掉的一项。
        let redo = if following {
            std::mem::take(&mut app.redo)
        } else {
            vec![]
        };
        let reused_checkpoint = following && app.undo.last() == Some(&app.doc);
        let trimmed =
            (following && app.undo.len() >= 48 && !reused_checkpoint).then(|| app.undo.remove(0));
        let placed = if entry.blueprint.is_some() {
            app.place_entry(entry, at, connection, following)
        } else {
            let mut g = app.g().clone();
            insert(&mut g, node)
                .and_then(|idx| app.finish_insertion(g, idx, connection, None, following))
        };
        if let Err(error) = placed {
            if following {
                app.redo = redo;
            }
            if let Some(first) = trimmed {
                app.undo.insert(0, first);
            }
            return Err(error);
        }
        if following {
            let index = app.canvas.selected[0];
            let id = app.g()["nodes"][index]["id"].clone();
            app.search_placement = Some(Placement {
                index,
                id,
                offset,
                moved: self
                    .release
                    .as_ref()
                    .map_or_else(Vec::new, |r| r.moved.clone()),
                redo,
                trimmed,
                reused_checkpoint,
                pointer: None,
                frozen: ctx.input(|i| i.key_down(Key::Space)),
                pan: Default::default(),
            });
        }
        Ok(())
    }
}

impl App {
    pub(in crate::app) fn placing_search(&self) -> bool {
        self.search_placement.is_some()
    }

    pub(in crate::app) fn update_placement(&mut self, ctx: &Context, viewport: Rect) {
        let Some(mut ghost) = self.search_placement.take() else {
            return;
        };
        if self.g()["nodes"][ghost.index]["id"] != ghost.id {
            return;
        }
        let mut finish = None;
        // 只接收选择结果之后的新移动事件。键入时鼠标可能位于弹窗另一侧，
        // 单纯读 hover_pos 会让尚未开始移动的节点瞬间跳过去。
        ctx.input(|i| {
            for event in &i.events {
                match event {
                    Event::Key {
                        key: Key::Escape | Key::Delete | Key::Backspace,
                        pressed: true,
                        ..
                    }
                    | Event::PointerButton {
                        button: PointerButton::Secondary,
                        pressed: true,
                        ..
                    } => {
                        finish = Some(false);
                        break;
                    }
                    Event::Key {
                        key: Key::Space,
                        pressed,
                        ..
                    } => {
                        ghost.frozen = *pressed;
                        ghost.pan = Default::default();
                    }
                    Event::PointerMoved(pos) if pos.is_finite() => {
                        // 原版按住空格时让指针在节点上重新选取抓点。过滤掉这段位移，
                        // 松开后沿用新的偏移。按事件顺序处理同帧的按下、移动与松开。
                        if ghost.frozen {
                            let [x, y] = pair(&self.g()["nodes"][ghost.index]["pos"]);
                            let fixed = ghost.pointer.map_or_else(
                                || Pos2::new(x, y),
                                |old| self.canvas.world(old) + ghost.offset,
                            );
                            ghost.offset = fixed - self.canvas.world(*pos);
                        }
                        ghost.pointer = Some(*pos);
                    }
                    Event::PointerButton {
                        button: PointerButton::Primary,
                        pressed: true,
                        pos,
                        ..
                    } if viewport.contains(*pos) => {
                        finish = Some(true);
                        break;
                    }
                    _ => {}
                }
            }
            if !i.focused {
                finish = Some(false);
            }
        });
        if finish == Some(false) {
            // 原版取消插入会删除临时节点；移线操作仍须断开已拔掉的那组旧线。
            // 从快照恢复后重放断线，可一起清理蓝图、分线点和动态控件副作用。
            self.history(false);
            // 连续编辑可能已把当前文档压在栈顶，checkpoint 此时会去重。
            // 取消不能连该历史项也一起弹掉，否则一次取消会改变之后的撤销路径。
            if ghost.reused_checkpoint {
                self.undo.push(self.doc.clone());
            }
            self.redo = ghost.redo;
            if let Some(first) = ghost.trimmed {
                self.undo.insert(0, first);
            }
            self.canvas.selected.clear();
            if !ghost.moved.is_empty()
                && let Err(e) = self.action(Action::DropMoved(ghost.moved))
            {
                self.status = e.to_string();
            }
            ctx.request_repaint();
            return;
        }
        if let Some(p) = ghost.pointer {
            if finish.is_none() && !ghost.frozen {
                self.canvas.offset -= ghost.pan.hover(ctx, viewport, p);
            }
            let at = self.canvas.world(p) + ghost.offset;
            let pos = [at.x, at.y];
            if pos.iter().all(|x| x.is_finite() && x.abs() < 1e8)
                && pair(&self.g()["nodes"][ghost.index]["pos"]) != pos
            {
                graph_mut(&mut self.doc, self.sub)["nodes"][ghost.index]["pos"] = json!(pos);
                self.geometry = None;
                self.dirty = None;
            }
        }
        if finish.is_none() {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            self.search_placement = Some(ghost);
        } else {
            ctx.request_repaint();
        }
    }
}
