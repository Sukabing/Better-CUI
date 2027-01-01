//! 只读的画布快捷键速查。面板属于窗口，切换文档或暂时关闭都保留所选页。
//! Ctrl+Shift+K 仍在统一入口按实际按下事件分发，面板不截获画布键盘命令。
use super::*;

#[derive(Default)]
pub(super) struct Shortcuts {
    pub(super) open: bool,
    view: bool,
}

type Section = (&'static str, &'static [(&'static str, &'static str)]);

// 按原版桌面端的分组排列，只列出本程序实际响应的组合。此处没有可编辑的键位映射。
const COMMON: &[Section] = &[
    (
        "工作流",
        &[
            ("打开工作流", "Ctrl+O"),
            ("保存工作流", "Ctrl+S"),
            ("中断本窗口任务", "Ctrl+Alt+Enter"),
            ("将选区转换为子图", "Ctrl+Shift+E"),
        ],
    ),
    (
        "节点",
        &[
            ("刷新节点定义", "R"),
            ("将选中节点分组", "Ctrl+G"),
            ("禁用或恢复", "Ctrl+M"),
            ("旁路或恢复", "Ctrl+B"),
            ("固定或解除固定", "P"),
            ("折叠或展开", "Alt+C"),
        ],
    ),
    (
        "队列",
        &[
            ("运行工作流", "Ctrl+Enter"),
            ("优先排队", "Ctrl+Shift+Enter"),
        ],
    ),
];
const VIEW: &[Section] = &[
    (
        "视图",
        &[
            ("放大", "Alt+="),
            ("缩小", "Alt+-"),
            ("适应选区或整图", "."),
            ("手形工具", "H"),
            ("选择工具", "V"),
            ("适应整图", "F"),
        ],
    ),
    (
        "面板控制",
        &[
            ("显示或隐藏快捷键", "Ctrl+Shift+K"),
            ("资产", "A"),
            ("节点库", "N"),
            ("模型库", "M"),
            ("工作流库", "W"),
            ("小地图", "Alt+Shift+M"),
        ],
    ),
];

fn section(ui: &mut Ui, (title, keys): Section) {
    ui.strong(title);
    ui.separator();
    for &(label, key) in keys {
        // 窄列允许键位换到下一行，不截断组合键或缩短操作名称。
        ui.horizontal_wrapped(|ui| {
            ui.label(label);
            ui.add_space((ui.available_width() - 146.).max(0.));
            ui.code(key);
        });
    }
    ui.add_space(12.);
}

impl Shortcuts {
    pub(super) fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        if !self.open {
            return;
        }
        // 原版首次占工作区的一半。限制拖动上限，避免缩小窗口时挤掉整个画布。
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
                        if ui.button("关闭").on_hover_text("Ctrl+Shift+K").clicked() {
                            self.open = false;
                            ui.ctx().request_repaint();
                        }
                    });
                });
                ui.separator();
                let sections = if self.view { VIEW } else { COMMON };
                egui::ScrollArea::vertical()
                    .id_salt(("shortcut-list", self.view))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // 保留第三列空位，让两页的章节标题在同一位置。
                        if ui.ctx().content_rect().width() >= 768. {
                            ui.columns(3, |cols| {
                                for (col, &item) in cols.iter_mut().zip(sections) {
                                    section(col, item);
                                }
                            });
                        } else {
                            for &item in sections {
                                section(ui, item);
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
