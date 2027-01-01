//! 窗口级快捷键速查和设置。切换文档保留键位，载入画布不能触发设置导入。
use super::*;
mod bindings;
#[cfg(test)]
mod checks;
mod editor;
pub(super) mod storage;
pub(super) use bindings::ActionId;
use bindings::{Bindings, Chord, ENTRIES};
use editor::Manager;

#[derive(Default)]
pub(super) struct Shortcuts {
    pub(super) open: bool,
    view: bool,
    map: Bindings,
    storage: Option<storage::Storage>,
    manager: Option<Manager>,
    load_error: Option<String>,
}

impl App {
    /// 仅实际用户窗口读取配置。导出、批处理、诊断和单元测试均从确定的默认表开始。
    pub(crate) fn load_user_settings(&mut self, ctx: &egui::Context) {
        let result = storage::path()
            .context("无法确定用户配置目录")
            .and_then(|path| {
                self.load_preferences(ctx, &path.with_file_name("settings.json"));
                self.shortcut_panel.load(&path)
            });
        if let Err(e) = result {
            let message = format!("快捷键配置未载入，使用默认键位 · {e:#}");
            self.status = message.clone();
            self.shortcut_panel.load_error = Some(message);
        }
    }

    #[cfg(all(windows, feature = "metrics"))]
    pub(crate) fn probe_keybindings(&mut self, path: &std::path::Path) -> Result<()> {
        self.shortcut_panel.load(path)
    }
    #[cfg(all(windows, feature = "metrics"))]
    pub(crate) fn shortcut_panel_open(&self) -> bool {
        self.shortcut_panel.open
    }
}

impl Shortcuts {
    fn load(&mut self, path: &std::path::Path) -> Result<()> {
        let (storage, bytes) = storage::Storage::open(path)?;
        let map = bytes
            .as_deref()
            .map(Bindings::decode)
            .transpose()?
            .unwrap_or_default();
        self.map = map;
        self.storage = Some(storage);
        self.load_error = None;
        Ok(())
    }

    pub(super) fn manager_closed(&self) -> bool {
        self.manager.is_none()
    }
    pub(super) fn lookup(&self, key: Key, mods: egui::Modifiers) -> Option<ActionId> {
        self.map.owner(Chord::event(key, mods))
    }

    pub(super) fn label(&self, id: ActionId, base: &str) -> String {
        self.map
            .keys(id)
            .next()
            .map_or_else(|| base.to_owned(), |c| format!("{base}   {}", c.label()))
    }

    fn section(&self, ui: &mut Ui, title: &str) {
        ui.strong(title);
        ui.separator();
        for entry in ENTRIES.iter().filter(|e| e.group == title) {
            ui.horizontal_wrapped(|ui| {
                ui.label(entry.label);
                ui.add_space((ui.available_width() - 146.).max(0.));
                let mut keys = self.map.keys(entry.action).peekable();
                if keys.peek().is_none() {
                    ui.weak("未绑定");
                }
                for chord in keys {
                    ui.code(chord.label());
                }
            });
        }
        ui.add_space(12.);
    }
    pub(super) fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        if !self.open {
            return;
        }
        let height = ui.available_height();
        Panel::bottom("keyboard-shortcuts")
            .default_size(height * 0.5)
            .resizable(true)
            .min_size(96.)
            .max_size(height * 0.8)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.view, false, "常用");
                    ui.selectable_value(&mut self.view, true, "视图控制");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .button("关闭")
                            .on_hover_text(self.label(ActionId::Panel, "显示或隐藏快捷键"))
                            .clicked()
                        {
                            self.open = false;
                            ui.ctx().request_repaint();
                        }
                        if ui.button("管理快捷键").on_hover_text("Ctrl+,").clicked() {
                            self.begin_manage(ui.ctx());
                        }
                    });
                });
                ui.separator();
                let groups: &[&str] = if self.view {
                    &["视图", "面板控制"]
                } else {
                    &["工作流", "节点", "队列"]
                };
                egui::ScrollArea::vertical()
                    .id_salt(("shortcut-list", self.view))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if ui.ctx().content_rect().width() >= 768. {
                            ui.columns(3, |cols| {
                                for (col, group) in cols.iter_mut().zip(groups) {
                                    self.section(col, group)
                                }
                            });
                        } else {
                            for group in groups {
                                self.section(ui, group);
                            }
                        }
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{gesture, text_control, tick};
    use egui::{Context, Event, Modifiers};

    #[test]
    fn shortcut_panel_keyboard_and_pointer() {
        let ctx = Context::default();
        let mut app = App::new(empty_workflow(), None, String::new());
        let before = app.doc.clone();
        tick(&ctx, &mut app, vec![]);
        let chord = Modifiers::CTRL | Modifiers::COMMAND | Modifiers::SHIFT;
        let press = |app: &mut App, mods: Modifiers| {
            for pressed in [true, true, false] {
                tick(
                    &ctx,
                    app,
                    vec![
                        Event::Key {
                            key: Key::K,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: mods,
                        },
                        Event::ModifiersChanged(Modifiers::NONE),
                    ],
                );
            }
        };
        press(&mut app, chord | Modifiers::ALT);
        assert!(!app.shortcut_panel.open);
        // 正在输入参数时只执行快捷键分发，不依赖编辑器的具体节点或控件类型。
        app.widget = Some((0, 0, Pos2::ZERO));
        for pressed in [true, false] {
            let input = egui::RawInput {
                events: vec![Event::Key {
                    key: Key::K,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: chord,
                }],
                ..Default::default()
            };
            ctx.run_ui(input, |ui| app.shortcuts(ui.ctx()))
                .textures_delta
                .clear();
        }
        assert!(!app.shortcut_panel.open);
        app.widget = None;
        press(&mut app, chord);
        assert!(app.shortcut_panel.open && !app.shortcut_panel.view);
        let p = text_control(&ctx, &mut app, "视图控制", 0.);
        assert!(p.y > 360.);
        gesture(&ctx, &mut app, p, p);
        assert!(app.shortcut_panel.view);
        text_control(&ctx, &mut app, "面板控制", 0.);
        tick(
            &ctx,
            &mut app,
            vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(app.shortcut_panel.open);
        press(&mut app, chord);
        assert!(!app.shortcut_panel.open);
        press(&mut app, chord);
        assert!(app.shortcut_panel.view);
        let p = text_control(&ctx, &mut app, "关闭", 0.);
        gesture(&ctx, &mut app, p, p);
        assert!(!app.shortcut_panel.open);
        assert_eq!(app.doc, before);
        assert!(app.undo.is_empty() && app.serial == 0);
    }
}
