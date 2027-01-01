//! 键位管理器先生成待确认的修改，再写盘，成功后切换内存映射。
//! 录制只处理当前窗口的新按键，不向系统注册全局快捷键。
use super::*;

#[derive(Default)]
pub(super) struct Manager {
    query: String,
    // 快捷键与画面分别保留搜索条件，切换页签时不交叉过滤。
    display: bool,
    settings_query: String,
    pending: Option<Pending>,
    error: String,
}

#[derive(Clone, Copy)]
enum Pending {
    Capture {
        action: ActionId,
        old: Option<Chord>,
        candidate: Option<Chord>,
    },
    Reset(ActionId),
    ResetAll,
}

impl Manager {
    /// Ctrl+V 等操作会由 winit 另外生成剪贴板事件。录制时一并消费，
    /// 不让它们进入底层画布或上一次编辑的文本框。
    fn record(&mut self, ctx: &egui::Context) {
        let Some(Pending::Capture { candidate, .. }) = &mut self.pending else {
            return;
        };
        ctx.input_mut(|i| {
            i.events.retain(|event| match event {
                egui::Event::Key {
                    pressed: true,
                    repeat: false,
                    key,
                    modifiers,
                    ..
                } => {
                    if *key != Key::Escape {
                        *candidate = Some(Chord::event(*key, *modifiers));
                        self.error.clear();
                    }
                    false
                }
                egui::Event::Key { .. }
                | egui::Event::Copy
                | egui::Event::Cut
                | egui::Event::Paste(_)
                | egui::Event::Text(_)
                | egui::Event::Ime(_) => false,
                _ => true,
            });
        });
    }

    fn dialog(&mut self, ui: &mut Ui, bindings: &Bindings, pending: Pending) -> Option<Bindings> {
        let mut proposed = bindings.clone();
        let mut enabled = true;
        let mut confirm = "保存";
        match pending {
            Pending::Capture {
                action,
                old,
                candidate,
            } => {
                ui.heading(action.entry().label);
                ui.label("按下希望使用的快捷键");
                ui.add_space(8.);
                if let Some(chord) = candidate {
                    ui.code(chord.label());
                    if let Err(e) = proposed.assign(action, old, chord) {
                        ui.colored_label(ui.visuals().warn_fg_color, e.to_string());
                        enabled = false;
                    } else if let Some(owner) = bindings.owner(chord)
                        && owner != action
                    {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            format!(
                                "快捷键已存在于「{}」，覆盖将解除该绑定。",
                                owner.entry().label
                            ),
                        );
                        confirm = "覆盖";
                    }
                } else {
                    ui.weak("等待按键…");
                    enabled = false;
                }
            }
            Pending::Reset(action) => {
                ui.heading("恢复默认快捷键");
                ui.label(action.entry().label);
                for &chord in action.entry().defaults {
                    ui.code(chord.label());
                    if let Some(owner) = bindings.owner(chord)
                        && owner != action
                    {
                        ui.label(format!("「{}」的自定义键位仍将优先。", owner.entry().label));
                    }
                }
                proposed.reset(action);
                confirm = "重置";
            }
            Pending::ResetAll => {
                ui.heading("重置所有快捷键？");
                ui.label("将移除所有自定义组合，恢复默认键位。");
                proposed = Bindings::default();
                confirm = "全部重置";
            }
        }
        ui.add_space(12.);
        ui.horizontal(|ui| {
            if ui.button("取消").clicked() {
                self.pending = None;
                self.error.clear();
            }
            if ui.add_enabled(enabled, Button::new(confirm)).clicked() {
                Some(proposed)
            } else {
                None
            }
        })
        .inner
    }

    fn list(&mut self, ui: &mut Ui, map: &Bindings) -> Option<Bindings> {
        let mut change = None;
        ui.horizontal(|ui| {
            ui.heading("管理快捷键");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("重置所有").clicked() {
                    self.pending = Some(Pending::ResetAll);
                }
            });
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text("搜索快捷键、命令或组合键")
                .desired_width(f32::INFINITY),
        );
        let query = self.query.trim().to_lowercase();
        ui.separator();
        egui::ScrollArea::vertical()
            .max_height(ui.ctx().content_rect().height() * 0.6)
            .show(ui, |ui| {
                for entry in ENTRIES {
                    let action = entry.action;
                    if ![entry.label, entry.group, entry.id]
                        .iter()
                        .any(|t| t.to_lowercase().contains(&query))
                        && !map
                            .keys(action)
                            .any(|c| c.label().to_lowercase().contains(&query))
                    {
                        continue;
                    }
                    ui.push_id(entry.id, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.strong(entry.label).on_hover_text(entry.id);
                            if ui.small_button("添加").clicked() {
                                self.pending = Some(Pending::Capture {
                                    action,
                                    old: None,
                                    candidate: None,
                                });
                            }
                            if ui
                                .add_enabled(
                                    !map.keys(action).eq(entry.defaults.iter().copied()),
                                    Button::new("重置").small(),
                                )
                                .clicked()
                            {
                                self.pending = Some(Pending::Reset(action));
                            }
                        });
                        let mut keys = map.keys(action).peekable();
                        if keys.peek().is_none() {
                            ui.weak("未绑定");
                        }
                        for chord in keys {
                            ui.horizontal_wrapped(|ui| {
                                let clicked = ui
                                    .button(chord.label())
                                    .on_hover_text("编辑快捷键")
                                    .clicked();
                                let edit = ui.small_button("编辑").clicked();
                                if clicked || edit {
                                    self.pending = Some(Pending::Capture {
                                        action,
                                        old: Some(chord),
                                        candidate: None,
                                    });
                                }
                                if ui.small_button("删除").clicked() {
                                    let mut proposed = map.clone();
                                    proposed.remove(action, chord);
                                    change = Some(proposed);
                                }
                            });
                        }
                        ui.separator();
                    });
                }
            });
        change
    }
}

impl Shortcuts {
    pub(in crate::app) fn begin_settings(&mut self, ctx: &egui::Context) {
        self.manager = Some(Manager {
            display: true,
            ..Default::default()
        });
        ctx.request_repaint();
    }

    pub(in crate::app) fn begin_manage(&mut self, ctx: &egui::Context) {
        self.manager = Some(Manager::default());
        ctx.request_repaint();
    }
    pub(super) fn commit(&mut self, map: Bindings) -> Result<()> {
        if let Some(message) = &self.load_error {
            anyhow::bail!("{message}");
        }
        if let Some(storage) = &mut self.storage {
            storage.write(&map.encode()?)?;
        }
        self.map = map;
        Ok(())
    }

    /// 返回本帧是否由弹窗持有键盘。关闭帧仍要阻止相同的事件穿透到画布。
    pub(in crate::app) fn manage(
        &mut self,
        ctx: &egui::Context,
        values: &mut crate::app::settings::Values,
        issue: Option<&str>,
    ) {
        let Some(mut manager) = self.manager.take() else {
            return;
        };
        manager.record(ctx);
        let mut close = false;
        let dialog = egui::Modal::new(egui::Id::unique("manage-shortcuts")).show(ctx, |ui| {
            let width = if manager.pending.is_some() {
                420.
            } else {
                630.
            };
            ui.set_width((ctx.content_rect().width() - 48.).clamp(100., width));
            if manager.pending.is_none() {
                ui.horizontal_wrapped(|ui| {
                    ui.heading("设置");
                    ui.selectable_value(&mut manager.display, true, "画面");
                    ui.selectable_value(&mut manager.display, false, "快捷键");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close = ui.button("完成").clicked();
                    });
                });
                ui.separator();
                if manager.display {
                    if let Some(e) = issue {
                        ui.colored_label(ui.visuals().error_fg_color, e);
                    }
                    values.show(ui, &mut manager.settings_query);
                    return None;
                }
            }
            if let Some(e) = &self.load_error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            if !manager.error.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, &manager.error);
            }
            if let Some(pending) = manager.pending {
                manager.dialog(ui, &self.map, pending)
            } else {
                manager.list(ui, &self.map)
            }
        });
        if manager.pending.is_none() && dialog.should_close() {
            close = true;
        }
        if let Some(next) = dialog.inner {
            match self.commit(next) {
                Ok(()) => {
                    manager.error.clear();
                    manager.pending = None;
                }
                Err(e) => manager.error = format!("无法保存 · {e:#}"),
            }
            ctx.request_repaint();
        }
        if !close {
            self.manager = Some(manager);
        }
    }
}
