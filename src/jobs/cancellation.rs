//! 批量取消只针对本窗口明确选择的已入队 ID。列表页会异步刷新，
//! 用 ID 和状态保存确认快照，绝不把旧行号解释成同一位置的新任务。
use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Selection {
    selected: BTreeSet<String>,
    // 等待项排在运行项前，先移除等待任务，减少中断后立即启动下一项的机会。
    confirm: Option<Vec<(bool, String)>>,
    pending: Option<Receiver<Result<bool>>>,
    notice: String,
}

type Runs = BTreeMap<u64, String>;

fn eligible(row: &Row, runs: &Runs) -> bool {
    row.live() && uuid::Uuid::try_parse(&row.id).is_ok() && runs.values().any(|id| id == &row.id)
}

impl Selection {
    pub(super) fn clear(&mut self) {
        self.selected.clear();
        self.confirm = None;
        self.notice.clear();
    }

    pub(super) fn idle(&self) -> bool {
        self.pending.is_none() && self.confirm.is_none()
    }

    /// 确认期间刷新或关闭面板，任务跟踪仍由 App 的 WS 生命周期管理。
    /// 后端只返回聚合结果，不主动从 runs 删除任何条目。
    pub(super) fn received(&mut self, ctx: &egui::Context) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        self.notice = match rx.try_recv() {
            Ok(Ok(true)) => "已请求取消，请以刷新后的队列为准。".into(),
            Ok(Ok(false)) => "没有任务被取消，所选任务可能已经结束。".into(),
            Ok(Err(e)) => format!("未确认批量取消 · {e:#}"),
            Err(mpsc::TryRecvError::Disconnected) => "未收到取消回执，请刷新检查。".into(),
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return false;
            }
        };
        self.pending = None;
        true
    }

    pub(super) fn checkbox(&mut self, ui: &mut Ui, row: &Row) {
        let mut checked = self.selected.contains(&row.id);
        if ui
            .add_enabled(
                self.idle() && uuid::Uuid::try_parse(&row.id).is_ok(),
                egui::Checkbox::without_text(&mut checked),
            )
            .on_hover_text("选择这项任务参与批量取消")
            .changed()
        {
            self.notice.clear();
            if checked {
                self.selected.insert(row.id.clone());
            } else {
                self.selected.remove(&row.id);
            }
        }
    }

    fn reconcile(&mut self, rows: &[Row], runs: &Runs) -> Vec<(bool, String)> {
        let mut current: Vec<_> = rows
            .iter()
            .filter(|r| eligible(r, runs) && self.selected.contains(&r.id))
            .map(|r| (r.status == "in_progress", r.id.clone()))
            .collect();
        current.sort_unstable();
        current.dedup();
        self.selected
            .retain(|id| current.iter().any(|(_, s)| id == s));
        if self.confirm.as_ref().is_some_and(|old| old != &current) {
            self.confirm = None;
            self.notice = "所选任务已变化，请重新核对后再确认。".into();
        }
        current
    }

    /// 请求始终使用刚核对的确认快照。期间加入的新任务和未取得 ID 的
    /// 后续批次都不会自动加入，停止追加仍使用单独操作。
    fn dispatch(&mut self, base: &str, rows: &[Row], runs: &Runs) {
        let current = self.reconcile(rows, runs);
        if self.pending.is_some() || current.is_empty() || self.confirm.as_ref() != Some(&current) {
            return;
        }
        let ids: Vec<_> = current.into_iter().map(|(_, id)| id).collect();
        let base = base.to_owned();
        let (tx, rx) = mpsc::channel();
        self.clear();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(backend::cancel_batch(&base, &ids));
        });
    }

    pub(super) fn controls(
        &mut self,
        ui: &mut Ui,
        base: &str,
        rows: &[Row],
        runs: &Runs,
        fresh: bool,
    ) {
        if self.pending.is_some() {
            ui.weak("正在请求批量取消…");
            return;
        }
        if !fresh {
            self.clear();
            return;
        }
        self.reconcile(rows, runs);
        if let Some(ids) = &self.confirm {
            let active = ids.iter().filter(|(running, _)| *running).count();
            ui.colored_label(
                Color32::LIGHT_YELLOW,
                format!("取消 {} 项？其中 {active} 项正在运行。", ids.len()),
            );
            ui.small("等待项可能已开始。取消会中断所选执行，不会停止后续追加。");
            ui.horizontal(|ui| {
                if ui.button("确认取消").clicked() {
                    self.dispatch(base, rows, runs);
                    ui.ctx().request_repaint();
                }
                if ui.button("返回选择").clicked() {
                    self.confirm = None;
                }
            });
        } else if rows.iter().any(|r| eligible(r, runs)) {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 5.;
                for (label, waiting) in [("全选本页", false), ("只选等待", true)] {
                    if ui
                        .small_button(label)
                        .on_hover_text("只选本页由本窗口提交且仍在跟踪的任务")
                        .clicked()
                    {
                        self.selected = rows
                            .iter()
                            .filter(|r| eligible(r, runs) && (!waiting || r.status == "pending"))
                            .map(|r| r.id.clone())
                            .collect();
                        self.notice.clear();
                    }
                }
                if ui.small_button("清空选择").clicked() {
                    self.clear();
                }
            });
            if !self.selected.is_empty()
                && ui
                    .button(format!("取消所选 {} 项…", self.selected.len()))
                    .clicked()
            {
                self.confirm = Some(self.reconcile(rows, runs));
                self.notice.clear();
            }
        }
        if !self.notice.is_empty() {
            ui.label(&self.notice);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, status: &str) -> Row {
        Row {
            id: id.into(),
            status: status.into(),
            detail: Default::default(),
            priority: 0.,
            seconds: None,
            output: String::new(),
            preview: None,
            inspect: None,
        }
    }

    #[test]
    fn batch_cancel_tracks_ids_and_requires_new_confirmation_on_start() {
        let [a, b, other] = [1, 2, 3].map(|n| uuid::Uuid::from_u128(n).to_string());
        let mut runs = Runs::from([(1, a.clone()), (2, b.clone()), (3, String::new())]);
        let mut rows = vec![
            row(&a, "pending"),
            row(&other, "pending"),
            row(&b, "pending"),
        ];
        let mut s = Selection::default();
        s.selected.extend([a.clone(), b.clone(), other.clone()]);
        s.confirm = Some(s.reconcile(&rows, &runs));
        assert_eq!(s.selected.len(), 2);
        assert!(!s.selected.contains(&other));
        rows.reverse();
        s.reconcile(&rows, &runs);
        assert!(s.confirm.is_some(), "改变显示顺序不改变选择");
        rows[0].status = "in_progress".into();
        s.dispatch("http://127.0.0.1:0", &rows, &runs);
        assert!(s.idle() && !s.notice.is_empty());
        s.confirm = Some(s.reconcile(&rows, &runs));
        assert_eq!(
            s.confirm.as_ref().unwrap(),
            &vec![(false, a.clone()), (true, b.clone())]
        );
        runs.remove(&1);
        s.dispatch("http://127.0.0.1:0", &rows, &runs);
        assert!(s.idle() && !s.selected.contains(&a));
        rows[0].status = "completed".into();
        s.reconcile(&rows, &runs);
        assert!(s.selected.is_empty());
    }

    #[test]
    fn batch_cancel_forgets_unconfirmed_entries_but_keeps_receipt() {
        let mut d = Drawer::default();
        d.cancel.selected.insert("old".into());
        d.cancel.confirm = Some(vec![(false, "old".into())]);
        d.select(Query::default());
        assert!(d.cancel.idle() && d.cancel.selected.is_empty());
        let (tx, rx) = mpsc::channel();
        d.cancel.pending = Some(rx);
        d.close();
        assert!(!d.cancel.idle());
        tx.send(Ok(false)).unwrap();
        assert!(d.cancel.received(&egui::Context::default()));
        assert!(d.cancel.notice.contains("没有任务被取消"));
    }

    #[test]
    fn batch_cancel_posts_one_request_and_never_falls_back() -> Result<()> {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let base = format!("http://{}", listener.local_addr()?);
        let ids = [1, 2].map(|n| uuid::Uuid::from_u128(n).to_string());
        // 预检失败时不连接服务器。若误发请求，后续读取的首个 JSON 就不会匹配。
        assert!(backend::cancel_batch(&base, &[]).is_err());
        assert!(backend::cancel_batch(&base, &[ids[0].clone(), ids[0].clone()]).is_err());
        assert!(backend::cancel_batch(&base, &["bad-id".into()]).is_err());
        let expected = ids.clone();
        let server = std::thread::spawn(move || -> Result<()> {
            for (code, reply) in [
                (200, r#"{"cancelled":true}"#),
                (200, r#"{"cancelled":false}"#),
                (200, r#"{"other":true}"#),
                (404, "{}"),
            ] {
                let (mut socket, _) = listener.accept()?;
                let mut reader = BufReader::new(&socket);
                let mut line = String::new();
                reader.read_line(&mut line)?;
                assert_eq!(line.trim(), "POST /api/jobs/cancel HTTP/1.1");
                let mut len = 0;
                loop {
                    line.clear();
                    reader.read_line(&mut line)?;
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = n.trim().parse::<usize>()?;
                    }
                }
                let mut bytes = vec![0; len];
                reader.read_exact(&mut bytes)?;
                assert_eq!(
                    serde_json::from_slice::<V>(&bytes)?,
                    serde_json::json!({"job_ids":expected})
                );
                write!(
                    socket,
                    "HTTP/1.1 {code} test\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{reply}",
                    reply.len()
                )?;
            }
            Ok(())
        });
        assert!(backend::cancel_batch(&base, &ids)?);
        assert!(!backend::cancel_batch(&base, &ids)?);
        assert!(backend::cancel_batch(&base, &ids).is_err());
        assert!(backend::cancel_batch(&base, &ids).is_err());
        server.join().unwrap()?;
        Ok(())
    }
}
