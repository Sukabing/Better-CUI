//! 历史操作只向 /history 发请求。运行和等待中的条目归队列管理，不能通过
//! 取消接口代替删除。后端历史通常由所有客户端共享，确认前明确展示作用范围。
use super::*;
use std::collections::BTreeSet;

type Runs = BTreeMap<u64, String>;

fn eligible(row: &Row, runs: &Runs) -> bool {
    matches!(row.status.as_str(), "completed" | "failed" | "cancelled")
        && backend::valid_id(&row.id)
        && !runs.values().any(|id| id == &row.id)
}

#[derive(Clone, Debug, PartialEq)]
enum Request {
    // 记录状态和 ID，刷新后若有消失或状态改变，要求用户重新确认。
    Selected(Vec<(String, String)>),
    // 清空操作须从单独的按钮触发。空选区不能隐式升级成全库操作。
    All,
}

impl Request {
    fn body(&self) -> Result<V> {
        match self {
            Self::All => Ok(serde_json::json!({"clear":true})),
            Self::Selected(items) => {
                ensure!(
                    !items.is_empty() && items.len() <= PAGE,
                    "请选择本页历史记录"
                );
                let ids: Vec<_> = items.iter().map(|(id, _)| id).collect();
                ensure!(ids.iter().all(|id| backend::valid_id(id)), "历史编号无效");
                Ok(serde_json::json!({"delete":ids}))
            }
        }
    }

    fn post(&self, base: &str) -> Result<()> {
        ensure!(crate::valid_server(base), "后端地址无效");
        let reply = backend::http()
            .post(format!("{base}/history"))
            .send_json(self.body()?)?;
        // ComfyUI 的回执为空，且删不存在的 ID 也返回 200。不要展示推测的删除数量。
        ensure!(
            reply.status().is_success(),
            "历史请求被拒绝 · HTTP {}",
            reply.status()
        );
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Removal {
    editing: bool,
    selected: BTreeSet<String>,
    confirm: Option<(String, Request)>,
    sent: Option<Receiver<Result<()>>>,
    clearing: bool,
    notice: String,
    // 诊断窗口永远不接收远端地址，计数仅在实际绘制确认区时推进。
    replay_frames: Option<u64>,
    #[cfg(test)]
    pub(crate) hits: BTreeMap<String, egui::Pos2>,
}

impl Removal {
    /// 关闭、翻页或改变筛选时放弃草稿，已经发出的请求仍须接收一次回执。
    pub(super) fn reset(&mut self) {
        self.editing = false;
        self.selected.clear();
        self.confirm = None;
        self.notice.clear();
    }

    pub(super) fn received(&mut self, ctx: &egui::Context) -> bool {
        let Some(rx) = &self.sent else { return false };
        self.notice = match rx.try_recv() {
            Ok(Ok(())) => "后端已接收历史请求，请核对刷新后的记录。".into(),
            Ok(Err(e)) => format!("未确认删除 · {e:#}。请核对刷新后的历史。"),
            Err(mpsc::TryRecvError::Disconnected) => "未收到回执，请核对刷新后的历史。".into(),
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(80));
                return false;
            }
        };
        self.sent = None;
        self.clearing = false;
        true
    }

    fn reconcile(&mut self, base: &str, rows: &[Row], runs: &Runs) -> Request {
        let mut items: Vec<_> = rows
            .iter()
            .filter(|r| eligible(r, runs) && self.selected.contains(&r.id))
            .map(|r| (r.id.clone(), r.status.clone()))
            .collect();
        items.sort_unstable();
        items.dedup();

        self.selected
            .retain(|id| items.iter().any(|(found, _)| found == id));
        let current = Request::Selected(items);
        if self.confirm.as_ref().is_some_and(|(source, action)| {
            base != source
                || match action {
                    Request::Selected(_) => action != &current,
                    Request::All => !runs.is_empty(),
                }
        }) {
            self.confirm = None;
            self.notice = "后端或任务已变化，请重新核对。".into();
        }
        current
    }

    pub(super) fn checkbox(&mut self, ui: &mut Ui, row: &Row, runs: &Runs) {
        if !self.editing || !eligible(row, runs) {
            return;
        }
        let mut checked = self.selected.contains(&row.id);
        let response = ui
            .add_enabled(
                self.confirm.is_none(),
                egui::Checkbox::without_text(&mut checked),
            )
            .on_hover_text("选择这条历史记录");
        #[cfg(test)]
        self.hits.insert(row.id.clone(), response.rect.center());
        if response.changed() {
            if checked {
                self.selected.insert(row.id.clone());
            } else {
                self.selected.remove(&row.id);
            }
            self.notice.clear();
        }
    }

    pub(super) fn controls(
        &mut self,
        ui: &mut Ui,
        base: &str,
        rows: &[Row],
        runs: &Runs,
        fresh: bool,
    ) {
        #[cfg(test)]
        self.hits.clear();
        if self.sent.is_some() {
            ui.weak("正在处理历史请求…");
            return;
        }
        if !fresh {
            // 读取失败会使选择失效，但不应掩盖刚收到的写入回执。
            self.editing = false;
            self.selected.clear();
            self.confirm = None;
            if !self.notice.is_empty() {
                ui.label(&self.notice);
            }
            return;
        }
        let current = self.reconcile(base, rows, runs);
        if !self.editing {
            if rows.iter().any(|r| eligible(r, runs)) && ui.small_button("管理历史…").clicked()
            {
                self.notice.clear();
                self.editing = true;
            }
        } else if let Some((source, request)) = &self.confirm {
            if let Some(frames) = &mut self.replay_frames {
                *frames += 1;
            }
            let all = *request == Request::All;
            let warning = match request {
                Request::All => "清空整个后端的所有历史？包括其他客户端、其他页和筛选外的记录，以及后端实际清空前完成的任务。".to_owned(),
                Request::Selected(items) => format!("删除选中的 {} 条后端历史？其他客户端也将看不到这些记录。",items.len()),
            };
            ui.colored_label(Color32::LIGHT_YELLOW, warning);
            ui.small(if source.is_empty() {
                "离线演示"
            } else {
                source
            });
            if let Request::Selected(items) = request {
                egui::ScrollArea::vertical()
                    .id_salt("remove-ids")
                    .max_height(61.)
                    .show(ui, |ui| {
                        for (id, _) in items {
                            ui.small(id);
                        }
                    });
            }
            ui.small("操作无法撤销。保留输出文件，不取消队列任务。");
            ui.horizontal(|ui| {
                if ui.button("返回选择").clicked() {
                    self.confirm = None;
                }
                if ui
                    .add(
                        Button::new(if all {
                            "确认清空全部历史"
                        } else {
                            "确认删除所选"
                        })
                        .fill(Color32::from_rgb(142, 48, 42)),
                    )
                    .clicked()
                    && let Some((target, action)) = self.confirm.take()
                {
                    let (tx, rx) = mpsc::channel();
                    self.reset();
                    self.clearing = all;
                    self.sent = Some(rx);
                    std::thread::spawn(move || {
                        let _ = tx.send(action.post(&target));
                    });
                    ui.ctx().request_repaint();
                }
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("全选本页").clicked() {
                    self.selected = rows
                        .iter()
                        .filter(|r| eligible(r, runs))
                        .map(|r| r.id.clone())
                        .collect();
                }
                if ui.small_button("清空选择").clicked() {
                    self.selected.clear();
                }
                if ui.small_button("退出管理").clicked() {
                    self.reset();
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !self.selected.is_empty(),
                        Button::new(format!("删除所选 {} 条…", self.selected.len())),
                    )
                    .clicked()
                    && current.body().is_ok()
                {
                    self.confirm = Some((base.into(), current));
                }
                if ui
                    .add_enabled(runs.is_empty(), Button::new("清空全部历史…"))
                    .on_hover_text("清空后端全部历史，不受当前筛选和分页限制")
                    .on_disabled_hover_text("请等待本窗口跟踪的任务结束")
                    .clicked()
                {
                    self.confirm = Some((base.into(), Request::All));
                }
            });
        }
        if !self.notice.is_empty() {
            ui.label(&self.notice);
        }
    }
}

impl Drawer {
    pub(crate) fn history_writing(&self) -> bool {
        self.removal.sent.is_some()
    }

    pub(crate) fn history_clearing(&self) -> bool {
        self.removal.clearing
    }

    /// 必须在窗口级轮询。用户可在回执到达前关闭抽屉，切换服务前仍要
    /// 消费原服务的结果，并废弃写入前发出的列表查询。关闭时不发新查询。
    pub(crate) fn poll_history_write(&mut self, ctx: &egui::Context) -> Option<String> {
        if !self.removal.received(ctx) {
            return None;
        }
        self.pending = None;
        self.page.rows.clear();
        self.refresh();
        Some(self.removal.notice.clone())
    }

    /// 探测专用固定快照，与真实任务隔离。跳过联网刷新，且空地址不能用于提交。
    pub(crate) fn history_sample(&mut self) {
        self.open = true;
        self.page.rows = ["completed", "failed", "cancelled", "completed"]
            .into_iter()
            .enumerate()
            .map(|(i, status)| Row {
                id: format!("demo-{:03}", i + 1),
                status: status.into(),
                detail: Default::default(),
                priority: 0.,
                seconds: Some(1.5 + i as f64),
                output: [
                    "海边日落 · 第一版",
                    "模型文件未找到",
                    "已停止的批次",
                    "海边日落 · 第二版",
                ][i]
                    .into(),
                preview: None,
                inspect: None,
            })
            .collect();
        self.page.total = self.page.rows.len();
        self.removal.editing = true;
        self.removal
            .selected
            .extend(["demo-001".into(), "demo-003".into()]);
        let request = self.removal.reconcile("", &self.page.rows, &Runs::new());
        self.removal.confirm = Some((String::new(), request));
        self.removal.replay_frames = Some(0);
    }

    pub(crate) fn verify_history_sample(&self) -> Result<()> {
        if let Some(frames) = self.removal.replay_frames {
            ensure!(
                frames > 0
                    && self.removal.sent.is_none()
                    && self.page.rows.len() == 4
                    && self.removal.selected.len() == 2
                    && self.removal.confirm.is_some(),
                "任务历史确认未正常绘制"
            );
            println!("history_confirmation_frames={frames} selected=2 requests=0");
        }
        Ok(())
    }
    pub(super) fn history_replay(&self) -> bool {
        self.removal.replay_frames.is_some()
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
    fn clear_only_posts_to_selected_server_and_rejects_redirect() -> Result<()> {
        use std::io::{BufRead, BufReader, Read, Write};
        // 清空只发给本测试自己的临时监听器。先关监听再返回 307，任何误跟随
        // 都会表现为连接失败，不能伪装成我们期望的原始 HTTP 307 回执。
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let base = format!("http://{}/prefix", listener.local_addr()?);
        let server = std::thread::spawn(move || -> Result<()> {
            let (mut peer, _) = listener.accept()?;
            drop(listener);
            peer.set_read_timeout(Some(Duration::from_secs(3)))?;
            let mut reader = BufReader::new(&peer);
            let mut headers = (&mut reader).lines();
            assert_eq!(headers.next().unwrap()?, "POST /prefix/history HTTP/1.1");
            let mut size = 0;
            for line in headers {
                let line = line?;
                if line.is_empty() {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    size = n.trim().parse::<usize>()?;
                }
            }
            assert!(size > 0 && size < 128);
            let mut body = vec![0; size];
            reader.read_exact(&mut body)?;
            assert_eq!(
                serde_json::from_slice::<V>(&body)?,
                serde_json::json!({"clear":true})
            );
            peer.write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /other\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
            Ok(())
        });
        let error = Request::All.post(&base).unwrap_err();
        server.join().unwrap()?;
        assert!(error.to_string().contains("307"), "{error:#}");
        Ok(())
    }

    #[test]
    fn hidden_drawer_finishes_clear_and_releases_submission_guard() {
        let ctx = egui::Context::default();
        let mut drawer = Drawer::default();
        let (tx, rx) = mpsc::channel();
        drawer.removal.sent = Some(rx);
        drawer.removal.clearing = true;
        drawer.close();
        assert!(drawer.poll_history_write(&ctx).is_none());
        assert!(drawer.history_writing() && drawer.history_clearing());
        drop(tx);
        assert!(
            drawer
                .poll_history_write(&ctx)
                .unwrap()
                .contains("未收到回执")
        );
        assert!(!drawer.history_writing() && !drawer.history_clearing());
        assert!(drawer.poll_history_write(&ctx).is_none());
    }

    #[test]
    fn history_remove_tracks_ids_and_invalidates_stale_confirmation() -> Result<()> {
        let base = "http://localhost";
        let mut rows = vec![
            row("a", "completed"),
            row("b", "cancelled"),
            row("c", "failed"),
            row("running", "in_progress"),
            row("q", "pending"),
            row("u", "unknown"),
            row("bad/id", "completed"),
        ];
        let runs = BTreeMap::from([(1, "c".to_owned())]);
        let mut state = Removal {
            editing: true,
            selected: rows.iter().map(|r| r.id.clone()).collect(),
            ..Default::default()
        };
        let selected = state.reconcile(base, &rows, &runs);
        assert_eq!(selected.body()?, serde_json::json!({"delete":["a","b"]}));
        state.confirm = Some((base.into(), selected));
        rows.swap(0, 1);
        state.reconcile(base, &rows, &runs);
        assert!(state.confirm.is_some());
        rows[0].status = "pending".into();
        state.reconcile(base, &rows, &runs);
        assert!(state.confirm.is_none());
        assert_eq!(state.selected, BTreeSet::from(["a".to_owned()]));
        state.confirm = Some((base.into(), Request::All));
        state.reconcile(base, &rows, &runs);
        assert!(state.confirm.is_none());
        state.confirm = Some((base.into(), Request::All));
        state.reconcile("https://localhost", &rows, &Runs::new());
        assert!(state.confirm.is_none());
        state.reset();
        assert!(state.reconcile(base, &rows, &runs).body().is_err());
        assert_eq!(Request::All.body()?, serde_json::json!({"clear":true}));
        Ok(())
    }
}
