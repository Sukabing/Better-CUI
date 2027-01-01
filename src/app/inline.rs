//! 画布里的多行文本框。未选中的节点保留轻量预览，同时最多创建一个可滚动的编辑器。
//! 每次改动即时写入工作流，文档级撤销按一次聚焦合并，框内的逐次撤销由 egui 管理。
use super::*;
use crate::canvas::{TextField, zoom_font};
use egui::{Id, StrokeKind, TextEdit, UiBuilder, text::CCursorRange};

pub(super) struct Session {
    id: Id,
    pub(super) grouped: bool,
    composing: Option<Composition>,
}

/// egui 把未确认的拼音直接插入传入的缓冲区。单独保存这份草稿，确保自动保存、
/// Ctrl+S、队列和文档历史始终只看到已上屏的内容。取消组词时还原原来的选区。
struct Composition {
    draft: String,
    before: egui::text_edit::TextEditState,
}

impl Session {
    fn edit(
        &mut self,
        ui: &mut Ui,
        field: TextField,
        at: Pos2,
        fresh: bool,
        value: &mut String,
    ) -> bool {
        use egui::{Event, ImeEvent};
        let ctx = ui.ctx().clone();
        // Windows 可能在同一帧先发空 Preedit 再发 Commit，按最后的事件决定是否上屏。
        let phase = ctx.input(|i| {
            i.events.iter().rev().find_map(|event| match event {
                Event::Ime(ImeEvent::Preedit { text, .. }) => Some((!text.is_empty(), false)),
                Event::Ime(ImeEvent::Commit(text)) => Some((false, !text.is_empty())),
                _ => None,
            })
        });
        if phase == Some((true, false)) && self.composing.is_none() {
            let before = TextEdit::load_state(&ctx, self.id).unwrap_or_default();
            // egui 的状态浅拷贝共享撤销栈，草稿需使用独立的栈。
            let mut temporary = egui::text_edit::TextEditState::default();
            temporary.cursor = before.cursor;
            temporary.store(&ctx, self.id);
            self.composing = Some(Composition {
                draft: value.clone(),
                before,
            });
        }
        let Some(comp) = self.composing.as_mut() else {
            return show(ui, field, self.id, at, fresh, value);
        };
        show(ui, field, self.id, at, fresh, &mut comp.draft);
        if let Some((false, commit)) = phase {
            let comp = self.composing.take().unwrap();
            let mut state = comp.before;
            if commit {
                if let Some(after) = TextEdit::load_state(&ctx, self.id) {
                    state.cursor = after.cursor;
                }
                *value = comp.draft;
            }
            state.store(&ctx, self.id);
            ctx.request_repaint();
            return commit;
        }
        false
    }
}

/// 快捷键先取出再让 TextEdit 处理键盘事件，避免上下键额外移动光标。
pub(super) fn weight_keys(ctx: &egui::Context, id: Id, value: &mut String) -> bool {
    if !ctx.memory(|m| m.has_focus(id)) {
        return false;
    }
    let steps = ctx.input_mut(|i| {
        let mut steps = vec![];
        i.events.retain(|e| {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = e
                && (modifiers.ctrl || modifiers.command)
                && matches!(key, Key::ArrowUp | Key::ArrowDown)
            {
                steps.push(if *key == Key::ArrowUp { 0.05 } else { -0.05 });
                false
            } else {
                true
            }
        });
        steps
    });
    if steps.is_empty() {
        return false;
    }
    let Some(mut state) = TextEdit::load_state(ctx, id) else {
        return false;
    };
    let Some(mut selection) = state.cursor.char_range() else {
        return false;
    };
    let mut changed = false;
    for delta in steps {
        if let Some(range) = super::weight::change(value, selection, delta) {
            selection = range;
            changed = true;
        }
    }
    if changed {
        state.cursor.set_char_range(Some(selection));
        state.store(ctx, id);
    }
    changed
}

/// 用独立子 UI 裁剪编辑内容，滚动只影响当前字段。指针松开时才收到来自画布的
/// 激活事件，因此第一帧手动按排版结果定位插入点，后续点击、选区、输入法交给 egui。
fn show(
    ui: &mut Ui,
    field: TextField,
    id: Id,
    click: Pos2,
    fresh: bool,
    value: &mut String,
) -> bool {
    let area = field.rect;
    let ctx = ui.ctx().clone();
    let mut inner = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(area)
            .layout(Layout::top_down(Align::Min)),
    );
    inner.set_clip_rect(area.intersect(ui.clip_rect()));
    ui.painter()
        .rect_filled(area.expand(2.), 3, C::from_rgb(26, 30, 39));
    ui.painter()
        .rect_stroke(area.expand(2.), 3, (1., BLUE), StrokeKind::Inside);
    if fresh {
        ctx.memory_mut(|m| m.request_focus(id));
        // 同一个文档位置可能已被撤销、重开或换成另一个工作流，禁止沿用旧的文本撤销栈。
        TextEdit::store_state(&ctx, id, Default::default());
    }
    // JSON 的键和值都不参与提示词加权，保留编辑器本身的光标移动行为。
    let weighted = !field.structured && weight_keys(&ctx, id, value);
    let mut out = egui::ScrollArea::vertical()
        .id_salt(id.with("scroll"))
        .min_scrolled_height(0.)
        .max_height(area.height())
        .auto_shrink([false, false])
        .show(&mut inner, |ui| {
            TextEdit::multiline(value)
                .id(id)
                // 和只读预览使用同一字号，避免首次点击时折行位置改变导致光标落错行。
                .font(zoom_font(field.font, ui.pixels_per_point()))
                .frame(egui::Frame::NONE)
                .margin(0)
                .desired_width(f32::INFINITY)
                .desired_rows(1)
                .min_size(vec2(0., area.height()))
                .show(ui)
        })
        .inner;
    if fresh {
        // 最初的松开事件属于底层画布；控件注册后再确立焦点，避免点击穿透导致失焦。
        out.response.request_focus();
        let cursor = out.galley.cursor_from_pos(click - out.galley_pos);
        out.state
            .cursor
            .set_char_range(Some(CCursorRange::one(cursor)));
        out.state.store(&ctx, id);
        ctx.request_repaint();
    }
    weighted || out.response.changed()
}

impl App {
    pub(super) fn end_inline(&mut self, ctx: &egui::Context) {
        self.canvas.editing = None;
        if let Some(session) = self.inline.take() {
            ctx.memory_mut(|m| m.surrender_focus(session.id));
            ctx.request_repaint();
        }
    }

    /// 保存和提交在同一帧的文本事件写入后执行。提前消费组合键，避免 Ctrl+Enter
    /// 既触发提交又向提示词追加换行。普通 Enter 始终由多行框处理。
    pub(super) fn inline_commands(
        &self,
        ctx: &egui::Context,
    ) -> (Option<bool>, Option<egui::Modifiers>) {
        if self.inline.is_none() {
            return (None, None);
        }
        ctx.input_mut(|i| {
            let mut save = None;
            let mut run = None;
            i.events.retain(|e| {
                if let egui::Event::Key {
                    pressed: true,
                    key,
                    modifiers,
                    repeat,
                    ..
                } = e
                    && modifiers.command
                {
                    if *key == Key::S && modifiers.shift && !modifiers.alt {
                        if !repeat {
                            save = Some(true);
                        }
                    } else if let Some(action) = self.shortcut_panel.lookup(*key, *modifiers) {
                        if action == super::ActionId::Save {
                            if !repeat {
                                save = Some(false);
                            }
                        } else if let Some(intent) = action.run_mods() {
                            if !repeat {
                                run = Some(intent);
                            }
                        } else {
                            return true;
                        }
                    } else {
                        return true;
                    }
                    return false;
                }
                true
            });
            (save, run)
        })
    }

    pub(super) fn inline_field(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx();
        let Some((idx, j, click)) = self.widget else {
            self.end_inline(ctx);
            return;
        };
        let area = self
            .canvas
            .fields
            .iter()
            .find(|f| f.node == idx && f.slot == j)
            .copied();
        let Some(field) = area.filter(|f| {
            // 过小或仅露出边缘的文本区仍使用原参数窗，确保光标和滚动条可见。
            let visible = f.rect.intersect(ui.clip_rect());
            visible.width() >= 92.
                && visible.height() >= 24.
                && f.font >= 8.
                && visible.contains(f.rect.min)
                && visible.contains(f.rect.max)
                && self.canvas.selected.last() == Some(&idx)
        }) else {
            self.end_inline(ctx);
            return;
        };
        let mut node = self.g()["nodes"][idx].clone();
        let inherited = crate::primitive::meta(self.g(), &node, &self.catalog);
        let meta = inherited
            .as_ref()
            .unwrap_or_else(|| crate::controls::editor_meta(&node, &self.catalog));
        let fields = prompt::editor_names(subgraphs(&self.doc), &node, meta);
        let Some(k) = fields.get(j) else {
            self.end_inline(ctx);
            return;
        };
        prepare_widgets(&mut node, meta, &fields);
        let id = Id::unique(("canvas-text", self.tabs.id(), self.sub, key(&node["id"]), k));
        let values = &mut node["widgets_values"];
        let target = if values.is_object() {
            values.get_mut(k)
        } else {
            values.get_mut(j)
        };
        let Some(V::String(value)) = target else {
            self.end_inline(ctx);
            return;
        };
        let fresh = self.inline.as_ref().is_none_or(|s| s.id != id);
        if !fresh
            && (ctx.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| !field.rect.expand(2.).contains(p))
            }) || !ctx.memory(|m| m.has_focus(id)))
        {
            self.widget = None;
            self.end_inline(ctx);
            return;
        }
        if fresh {
            self.end_inline(ctx);
            self.inline = Some(Session {
                id,
                grouped: false,
                composing: None,
            });
        }
        self.canvas.editing = Some(field.rect);
        if self
            .inline
            .as_mut()
            .unwrap()
            .edit(ui, field, click, fresh, value)
        {
            prompt::sync_fields(&mut node, &fields);
            // 多行共用参数也要更新各个下游，整段输入仍共用一次撤销。
            let mut next = None;
            if node["type"] == crate::primitive::CLASS {
                let mut g = self.g().clone();
                if let Err(e) = crate::primitive::write(&mut g, idx, node.clone(), &self.catalog) {
                    self.status = e.to_string();
                    return;
                }
                next = Some(g);
            }
            if !self.inline.as_ref().is_some_and(|s| s.grouped) {
                self.checkpoint();
                self.inline.as_mut().unwrap().grouped = true;
            }
            if let Some(next) = next {
                *self.edit() = next;
            } else {
                self.edit()["nodes"][idx] = node;
            }
            ui.ctx().request_repaint();
        }
    }
}

/// 仅 --text-probe 使用。以窗口实际计算的坐标激活第五行，随后每帧轮换
/// 选择、粘贴和权重快捷键。测试结束前核对结果，避免漏掉焦点后误测一个空闲窗口。
impl App {
    pub(crate) fn text_probe_input(&mut self, input: &mut egui::RawInput) -> Result<()> {
        use egui::{Event, Modifiers, PointerButton};
        let Some(step) = &mut self.text_probe else {
            return Ok(());
        };
        let i = *step;
        *step += 1;
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        if i < 3 {
            return Ok(());
        }
        if i < 5 {
            let pos = self
                .canvas
                .fields
                .iter()
                .find(|field| field.node == 1 && field.slot == 4)
                .ok_or_else(|| anyhow::anyhow!("第五行不可见"))?
                .rect
                .center();
            input.events.extend([
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed: i == 3,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ]);
        } else if i >= 6 {
            ensure!(self.inline.is_some(), "输入探针失去焦点");
            let stage = (i - 6) % 5;
            let previous = &self.doc["nodes"][1]["widgets_values"][4];
            if stage == 4 {
                ensure!(previous == "(蓝色玻璃:1.05)", "权重按键未生效");
            }
            if stage == 0 && i > 6 {
                ensure!(previous == "蓝色玻璃", "反向调整未还原正文");
            }
            input.events.push(match stage {
                0 | 2 => key(Key::A),
                1 => Event::Paste("蓝色玻璃".into()),
                3 => key(Key::ArrowUp),
                _ => key(Key::ArrowDown),
            });
        }
        Ok(())
    }
    pub(super) fn verify_text_probe(&self) -> Result<()> {
        let cycles = self.text_probe.unwrap_or_default().saturating_sub(6) / 5;
        ensure!(
            cycles >= 2 && self.inline.is_some() && self.undo.len() == 1 && self.serial == 0,
            "文本探针未完成"
        );
        println!(
            "text_cycles={cycles} history={} submissions=0",
            self.undo.len()
        );
        Ok(())
    }
}
