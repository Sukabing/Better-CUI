//! 等待任务原地调序。只发送用户看到的完整等待顺序、目标 ID 和新位置。
//! 每次写入都要求后端在队列互斥锁下比较快照，不用取消加重投模拟一次移动。
use super::*;
use anyhow::bail;

#[derive(Default)]
pub(super) struct Movement {
    edit: Option<Edit>,
    pending: Option<Receiver<Result<usize>>>,
    notice: String,
    #[cfg(test)]
    hits: BTreeMap<String, egui::Pos2>,
}

struct Edit {
    id: String,
    order: Vec<String>,
    position: usize,
}

/// 运行项只出现在面板总序号中。移动位置从等待区首项算起，包含其他页与其他客户端。
pub(super) fn snapshot(rows: &[Row]) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut order = Vec::new();
    for row in rows {
        if !backend::valid_id(&row.id) || !seen.insert(&row.id) {
            return vec![];
        }
        if row.status == "pending" {
            if !row.priority.is_finite() || order.len() >= 4096 {
                return vec![];
            }
            order.push(row.id.clone());
        }
    }
    order
}

fn local(base: &str) -> bool {
    url::Url::parse(base).is_ok_and(|url| match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain("localhost")) => true,
        _ => false,
    })
}

impl Edit {
    fn apply(self, base: &str) -> Result<usize> {
        ensure!(local(base), "调序扩展仅支持本机服务");
        let body =
            serde_json::json!({"pending": self.order, "id": self.id, "position": self.position});
        let mut response = match backend::http()
            .post(format!("{base}/better_cui/queue/move"))
            .header("X-Better-CUI-Queue", "1")
            .send_json(body)
        {
            Ok(r) => r,
            Err(ureq::Error::StatusCode(404 | 405)) => {
                bail!("请在本机后端安装 better_cui_queue 扩展")
            }
            Err(ureq::Error::StatusCode(409)) => {
                bail!("队列发生变化或优先级冲突，请刷新后重新选择")
            }
            Err(ureq::Error::StatusCode(403)) => bail!("后端拒绝调序，请使用本机直连"),
            Err(e) => return Err(e.into()),
        };
        let reply: V = response.body_mut().with_config().limit(4096).read_json()?;
        ensure!(
            reply["moved"] == self.id && reply["position"] == self.position,
            "移动回执与目标不符"
        );
        Ok(self.position)
    }
}

impl Movement {
    pub(super) fn clear(&mut self) {
        self.edit = None;
        self.notice.clear();
    }

    pub(super) fn idle(&self) -> bool {
        self.edit.is_none() && self.pending.is_none()
    }

    pub(super) fn button(&mut self, ui: &mut Ui, order: &[String], id: &str, base: &str) {
        if order.len() < 2 || !self.idle() {
            return;
        }
        let enabled = local(base);
        let hit = ui
            .add_enabled(enabled, Button::new("移动"))
            .on_disabled_hover_text("仅支持本机后端的 better_cui_queue 扩展")
            .on_hover_text("原地调整等待位置，需本机后端安装 better_cui_queue");
        #[cfg(test)]
        self.hits.insert(id.to_string(), hit.rect.center());
        if hit.clicked()
            && let Some(index) = order.iter().position(|s| s == id)
        {
            self.notice.clear();
            self.edit = Some(Edit {
                id: id.to_owned(),
                order: order.to_vec(),
                position: index + 1,
            });
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn controls(
        &mut self,
        ui: &mut Ui,
        base: &str,
        order: &[String],
        runs: &BTreeMap<u64, String>,
        fresh: bool,
    ) {
        #[cfg(test)]
        self.hits.clear();
        if self.pending.is_some() {
            ui.weak("正在调整等待顺序…");
            return;
        }
        if self
            .edit
            .as_ref()
            .is_some_and(|e| !fresh || order != e.order || !runs.values().any(|id| id == &e.id))
        {
            self.edit = None;
            self.notice = "队列已变化，请重新选择等待任务。".into();
        }
        if !self.notice.is_empty() {
            ui.small(&self.notice);
        }
        let Some(edit) = &mut self.edit else { return };
        let mut apply = false;
        let mut cancel = false;
        let count = order.len();
        let Some(index) = order.iter().position(|s| s == &edit.id) else {
            return;
        };
        ui.push_id(("move", &edit.id), |ui| {
            ui.label(format!(
                "移动 {} · 当前等待第 {} 位",
                &edit.id[..edit.id.len().min(8)],
                index + 1
            ))
            .on_hover_text(&edit.id);
            ui.horizontal_wrapped(|ui| {
                ui.label("移至第");
                ui.add(
                    egui::DragValue::new(&mut edit.position)
                        .range(1..=count)
                        .speed(0.1),
                );
                ui.label(format!("位 / {count}"));
                if ui.small_button("置顶").clicked() {
                    edit.position = 1;
                }
                if ui.small_button("置底").clicked() {
                    edit.position = count;
                }
            });
            ui.small("从等待区首项计数，含其他客户端任务。运行项不变。");
            ui.horizontal(|ui| {
                apply = ui
                    .add_enabled(edit.position != index + 1, Button::new("确认移动"))
                    .clicked();
                cancel = ui.button("返回队列").clicked();
            });
        });
        if cancel {
            self.clear();
        } else if apply && let Some(edit) = self.edit.take() {
            let (tx, rx) = mpsc::channel();
            self.pending = Some(rx);
            let base = base.to_owned();
            std::thread::spawn(move || {
                let _ = tx.send(edit.apply(&base));
            });
            ui.ctx().request_repaint();
        }
    }
}

impl Drawer {
    pub(crate) fn moving(&self) -> bool {
        self.movement.pending.is_some()
    }

    /// 面板关闭仍接收回执，切换服务器前必须等本次写入结束。丢弃所有写入前的
    /// 读请求和旧排序，响应丢失也只刷新列表，不自动重发移动命令。
    pub(crate) fn poll_move(&mut self, ctx: &egui::Context) -> Option<String> {
        let result = self.movement.pending.as_ref()?.try_recv();
        let message = match result {
            Ok(Ok(n)) => format!("已移至等待区第 {n} 位"),
            Ok(Err(e)) => format!("未确认移动 · {e:#}"),
            Err(mpsc::TryRecvError::Disconnected) => "移动回执丢失，请核对队列".into(),
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(80));
                return None;
            }
        };
        self.movement.pending = None;
        if self.query.scope == Scope::Queue {
            self.movement.notice.clone_from(&message);
        }
        self.pending = None;
        self.page = Page::default();
        self.refresh();
        Some(message)
    }
}

#[cfg(test)]
mod tests;
