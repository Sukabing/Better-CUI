//! 只保留任务面板实际显示的摘要。错误对象可能同时包含大段堆栈、插件输入和
//! 其他节点输出，禁止把整个对象留在任务行或写入剪贴板。
use super::*;
use std::fmt::Write;

#[derive(Default)]
pub(super) struct Detail {
    created: Option<i64>,
    started: Option<i64>,
    ended: Option<i64>,
    failure: String,
}

impl Detail {
    pub(super) fn read(job: &V) -> Self {
        let mut detail = Self {
            created: job["create_time"].as_i64(),
            started: job["execution_start_time"].as_i64(),
            ended: job["execution_end_time"].as_i64(),
            ..Default::default()
        };
        if job["status"] == "failed" {
            let error = &job["execution_error"];
            for (name, label, limit) in [
                ("node_id", "节点", 128),
                ("node_type", "节点类型", 256),
                ("exception_type", "错误类型", 256),
                ("exception_message", "错误信息", 4096),
            ] {
                let value = &error[name];
                let number;
                let raw = if let Some(raw) = value.as_str() {
                    raw.trim()
                } else if name == "node_id" && value.is_number() {
                    number = value.to_string();
                    &number
                } else {
                    continue;
                };
                if raw.is_empty() {
                    continue;
                }
                if !detail.failure.is_empty() {
                    detail.failure.push('\n');
                }
                let _ = write!(detail.failure, "{label}  ");
                let mut chars = raw.chars();
                detail.failure.extend(chars.by_ref().take(limit));
                if chars.next().is_some() {
                    detail.failure.push_str("…（已截断）");
                }
            }
        }
        detail
    }

    /// 只在展开时换算本地时间。字段缺失、时间倒退和旧服务都不推算等待时长。
    pub(super) fn show(&self, ui: &mut Ui, id: &str) {
        ui.add(
            egui::Label::new(RichText::new(id).monospace().small())
                .wrap()
                .selectable(true),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("复制任务 ID").clicked() {
                ui.ctx().copy_text(id.to_owned());
            }
            if !self.failure.is_empty()
                && ui
                    .small_button("复制错误摘要")
                    .on_hover_text("仅复制下方摘要。错误信息可能含本地路径或私人文字。")
                    .clicked()
            {
                ui.ctx().copy_text(self.failure.clone());
            }
        });
        for (label, stamp) in [
            ("创建", self.created),
            ("开始", self.started),
            ("结束", self.ended),
        ] {
            if let Some(time) = stamp.and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok()) {
                let local = time.to_zoned(jiff::tz::TimeZone::system());
                ui.small(format!("{label}  {}", local.strftime("%Y-%m-%d %H:%M:%S")));
            }
        }
        if let Some(wait) = self
            .started
            .zip(self.created)
            .and_then(|(s, c)| s.checked_sub(c))
            .filter(|w| *w >= 0)
        {
            ui.small(format!("排队等待  {:.2} s", wait as f64 / 1000.));
        }
        if !self.failure.is_empty() {
            ui.add(
                egui::Label::new(RichText::new(&self.failure).color(Color32::LIGHT_RED))
                    .wrap()
                    .selectable(true),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 从实际绘制的任务行打开详情，检查剪贴板指令，测试不会写入系统剪贴板。
    #[test]
    fn copy_id_and_failure_from_drawer() {
        let ctx = egui::Context::default();
        let mut d = Drawer::default();
        d.history_sample();
        d.removal.reset();
        let job = serde_json::json!({"status":"failed", "create_time":1700000000000_i64,
            "execution_start_time":1700000001500_i64, "execution_error":{"exception_message":"示例错误"}});
        d.page.rows[1].detail = Detail::read(&job);
        let mut frame = |events| {
            let raw = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(326., 850.),
                )),
                ..Default::default()
            };
            ctx.run_ui(raw, |ui| {
                d.show(ui, "http://127.0.0.1:1", &BTreeMap::new(), false, 0, "");
            })
        };
        for (name, expected) in [
            ("demo-002", None),
            ("复制任务 ID", Some("demo-002")),
            ("复制错误摘要", Some("错误信息  示例错误")),
        ] {
            frame(vec![]);
            let output = frame(vec![]);
            let at = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == name => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("找不到 {name}"));
            let pointer = |pressed| {
                vec![
                    egui::Event::PointerMoved(at),
                    egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ]
            };
            frame(pointer(true));
            let released = frame(pointer(false));
            let copied = released
                .platform_output
                .commands
                .iter()
                .find_map(|cmd| match cmd {
                    egui::OutputCommand::CopyText(value) => Some(value.as_str()),
                    _ => None,
                });
            assert_eq!(copied, expected);
        }
    }

    #[test]
    fn failure_only_includes_visible_fields() {
        let mut job = serde_json::json!({"status":"failed", "execution_error":{
            "node_id":43, "node_type":"Example", "exception_type":"BadInput",
            "exception_message":"字".repeat(4100), "traceback":["hidden"], "current_inputs":{"a":"secret"}
        }});
        let detail = Detail::read(&job);
        assert!(
            detail
                .failure
                .starts_with("节点  43\n节点类型  Example\n错误类型  BadInput")
        );
        assert_eq!(detail.failure.matches('字').count(), 4096);
        assert!(detail.failure.ends_with("…（已截断）"));
        assert!(!detail.failure.contains("hidden") && !detail.failure.contains("secret"));
        job["status"] = "completed".into();
        assert!(Detail::read(&job).failure.is_empty());
    }
}
