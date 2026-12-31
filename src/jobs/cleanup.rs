//! 历史由整个后端共享。把按 ID 删除和清空全库分开表示，空选区绝不解释为全选。
use super::*;
use serde_json::json;
use std::collections::BTreeSet;

#[cfg(test)]
#[path = "cleanup_tests.rs"]
mod tests;

enum Removal {
    Selected(Vec<String>),
    All,
}

impl Removal {
    fn post(&self, base: &str) -> Result<()> {
        ensure!(crate::valid_server(base), "后端地址无效");
        let body = match self {
            Self::Selected(ids) => {
                let mut seen = BTreeSet::new();
                ensure!(
                    (1..=PAGE).contains(&ids.len())
                        && ids
                            .iter()
                            .all(|id| backend::valid_id(id) && seen.insert(id)),
                    "所选历史记录编号无效或重复"
                );
                json!({"delete": ids})
            }
            Self::All => json!({"clear": true}),
        };
        // ComfyUI 只返回空的 200，不提供删除计数。绝不向重定向地址重发请求。
        let mut response = backend::http()
            .post(format!("{base}/history"))
            .config()
            .max_redirects(0)
            .build()
            .send_json(body)?;
        ensure!(
            response.status() == 200,
            "历史接口返回 {}",
            response.status()
        );
        ensure!(
            response
                .body_mut()
                .with_config()
                .limit(1024)
                .read_to_vec()?
                .is_empty(),
            "历史接口返回了意外内容"
        );
        Ok(())
    }
}

fn eligible(row: &Row) -> bool {
    matches!(row.status.as_str(), "completed" | "failed" | "cancelled")
        && backend::valid_id(&row.id)
}

enum Confirm {
    Selected,
    All {
        acknowledged: bool,
        total: usize,
        visible: BTreeSet<String>,
    },
}

fn can_clear(page: &Page, scope: Scope) -> bool {
    scope == Scope::All && !page.legacy && !page.rows.is_empty() && page.rows.iter().all(eligible)
}

#[derive(Default)]
pub(super) struct Selection {
    source: Option<String>,
    // 锁定任务编号与状态。确认期间不能改选，刷新导致选区变化时撤销确认。
    selected: BTreeMap<String, String>,
    confirm: Option<Confirm>,
    pending: Option<Receiver<Result<()>>>,
    notice: String,
}

impl Selection {
    pub(super) fn reset(&mut self) {
        self.source = None;
        self.selected.clear();
        self.confirm = None;
        self.notice.clear();
    }

    pub(super) fn writing(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn dismiss(&mut self) -> bool {
        if self.confirm.take().is_some() {
            return true;
        }
        if self.source.is_some() {
            self.reset();
            return true;
        }
        false
    }

    pub(super) fn received(&mut self, ctx: &egui::Context) -> Option<String> {
        let rx = self.pending.as_ref()?;
        self.notice = match rx.try_recv() {
            Ok(Ok(())) => "已请求删除历史，请以刷新结果为准。".into(),
            Ok(Err(e)) => format!("未确认历史删除结果，请刷新核对。{e:#}"),
            Err(mpsc::TryRecvError::Disconnected) => "未收到删除回执，请刷新核对。".into(),
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return None;
            }
        };
        self.pending = None;
        Some(self.notice.clone())
    }

    pub(super) fn checkbox(&mut self, ui: &mut Ui, row: &Row) {
        if self.source.is_none() || !eligible(row) {
            return;
        }
        let mut checked = self.selected.contains_key(&row.id);
        if ui
            .add_enabled(
                self.confirm.is_none(),
                egui::Checkbox::without_text(&mut checked),
            )
            .on_hover_text("选择要从后端删除的历史记录")
            .changed()
        {
            self.notice.clear();
            if checked {
                self.selected.insert(row.id.clone(), row.status.clone());
            } else {
                self.selected.remove(&row.id);
            }
        }
    }

    fn reconcile(&mut self, base: &str, page: &Page, scope: Scope) {
        if self.source.as_deref() != Some(base) || scope == Scope::Queue {
            self.reset();
            return;
        }
        let n = self.selected.len();
        self.selected.retain(|id, status| {
            let mut matches = page.rows.iter().filter(|r| &r.id == id);
            matches
                .next()
                .is_some_and(|r| eligible(r) && &r.status == status)
                && matches.next().is_none()
        });
        let changed = match &self.confirm {
            Some(Confirm::All { total, visible, .. }) => {
                !can_clear(page, scope)
                    || *total != page.total
                    || visible.len() != page.rows.len()
                    || page.rows.iter().any(|r| !visible.contains(&r.id))
            }
            _ => self.selected.len() != n,
        };
        if changed {
            self.confirm = None;
            self.notice = "历史记录已变化，请重新核对。".into();
        }
    }

    fn dispatch(&mut self, base: &str, page: &Page, scope: Scope) {
        self.reconcile(base, page, scope);
        let request = match self.confirm {
            Some(Confirm::Selected) if !self.selected.is_empty() => {
                Removal::Selected(self.selected.keys().cloned().collect())
            }
            Some(Confirm::All {
                acknowledged: true, ..
            }) if self.selected.is_empty() => Removal::All,
            _ => return,
        };
        let base = base.to_owned();
        let (tx, rx) = mpsc::channel();
        self.reset();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(request.post(&base));
        });
    }

    pub(super) fn controls(
        &mut self,
        ui: &mut Ui,
        base: &str,
        page: &Page,
        scope: Scope,
        busy: bool,
    ) {
        if self.pending.is_some() {
            ui.weak("正在删除后端历史…");
            return;
        }
        let rows = &page.rows;
        let available = rows.iter().any(eligible);
        if busy || !available {
            if self.source.is_some() {
                self.reset();
            }
            if busy && available {
                ui.add_enabled(false, Button::new("管理历史…").small())
                    .on_disabled_hover_text("请等待本窗口任务结束并成功刷新列表");
            }
        } else if self.source.is_none() {
            if ui.small_button("管理历史…").clicked() {
                self.notice.clear();
                self.source = Some(base.to_owned());
            }
        } else {
            self.reconcile(base, page, scope);
            if self.source.is_none() {
                return;
            }
            if let Some(confirm) = &mut self.confirm {
                ui.small(format!("后端 · {base}"));
                let (label, enabled) = match confirm {
                    Confirm::Selected => {
                        ui.colored_label(
                            Color32::LIGHT_YELLOW,
                            format!(
                                "删除所选 {} 条历史？其他用户也会失去这些记录。",
                                self.selected.len()
                            ),
                        );
                        ("确认删除", true)
                    }
                    Confirm::All { acknowledged, .. } => {
                        ui.colored_label(
                            Color32::LIGHT_RED,
                            "清空所有用户、所有页面的历史，包含刚结束的任务。",
                        );
                        ui.checkbox(acknowledged, "我确认可以清空整个后端的历史");
                        ("确认全部清空", *acknowledged)
                    }
                };
                ui.small("无法撤销。保留输出文件，不取消排队和运行中的任务。");
                ui.horizontal(|ui| {
                    if ui.button("返回选择").clicked() {
                        self.confirm = None;
                    }
                    if ui.add_enabled(enabled, Button::new(label)).clicked() {
                        self.dispatch(base, page, scope);
                        ui.ctx().request_repaint();
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("退出管理").clicked() {
                        self.reset();
                    }
                    if ui.small_button("全选本页历史").clicked() {
                        self.selected = rows
                            .iter()
                            .filter(|r| eligible(r))
                            .map(|r| (r.id.clone(), r.status.clone()))
                            .collect();
                        self.notice.clear();
                    }
                    if ui.small_button("取消选择").clicked() {
                        self.selected.clear();
                    }
                });
                if !self.selected.is_empty() {
                    if ui
                        .button(format!("删除所选 {} 条…", self.selected.len()))
                        .clicked()
                    {
                        self.notice.clear();
                        self.confirm = Some(Confirm::Selected);
                    }
                } else if can_clear(page, scope) && ui.small_button("清空全部历史…").clicked()
                {
                    self.notice.clear();
                    self.confirm = Some(Confirm::All {
                        acknowledged: false,
                        total: page.total,
                        visible: rows.iter().map(|r| r.id.clone()).collect(),
                    });
                }
            }
        }
        if !self.notice.is_empty() {
            ui.label(&self.notice);
        }
    }
}
