//! 用户主动核对才读取历史。每个查看器单独持有接收端，关闭查看器即丢弃；
//! 索引资产、离线图像和无效任务号不能借此向任意地址发起请求。
use super::*;

pub(in crate::gallery) struct Panel {
    base: String,
    task: String,
    visible: bool,
    pending: Option<Receiver<Result<String>>>,
    summary: Option<String>,
}

impl Panel {
    pub(super) fn new(base: &str, task: &str) -> Option<Self> {
        (!base.is_empty() && backend::valid_id(task)).then(|| Self {
            base: base.to_owned(),
            task: task.to_owned(),
            visible: false,
            pending: None,
            summary: None,
        })
    }

    pub(in crate::gallery) fn toggle(&mut self, ui: &mut Ui) {
        if ui
            .selectable_label(self.visible, "核对图库")
            .on_hover_text("读取本任务历史，在本机重算随机图库的抽取顺序。不会查询外站或运行任务。")
            .clicked()
        {
            self.visible = !self.visible;
        }
    }

    pub(in crate::gallery) fn show(&mut self, ui: &mut Ui) {
        if !self.visible {
            return;
        }
        if self.summary.is_none() && self.pending.is_none() {
            let url = format!("{}/history/{}", self.base, self.task);
            let task = self.task.clone();
            self.pending = Some(worker(move || {
                let history = backend::get(&backend::http(), &url)
                    .map_err(|_| anyhow::anyhow!("未能读取该任务的历史"))?;
                crate::board::draw::receipt::summarize(&history, &task)
            }));
        }
        if let Some(rx) = &self.pending {
            self.summary = Some(match rx.try_recv() {
                Ok(Ok(summary)) => summary,
                Ok(Err(error)) => error.to_string(),
                Err(mpsc::TryRecvError::Disconnected) => "读取历史的线程已退出".into(),
                Err(mpsc::TryRecvError::Empty) => {
                    ui.spinner();
                    ui.ctx().request_repaint_after(Duration::from_millis(40));
                    return;
                }
            });
            self.pending = None;
        }
        egui::ScrollArea::vertical()
            .id_salt("draw_check")
            .max_height((ui.available_height() * 0.25).min(180.))
            .show(ui, |ui| {
                ui.weak("序号从 1 开始。文字一致无法确认帖子、图片或原插件的随机规则。");
                if let Some(summary) = &self.summary {
                    ui.add(egui::Label::new(summary).wrap().selectable(true));
                }
                if ui.small_button("重新核对").clicked() {
                    self.summary = None;
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 关闭面板后迟到的回执只由原查看器持有。重新展开时也不能重复发起请求。
    #[test]
    fn draw_check_keeps_summary_local_to_one_viewer() {
        assert!(Panel::new("", "task").is_none());
        let mut check = Panel::new("http://127.0.0.1", "task").unwrap();
        let ctx = Context::default();
        let frame = |check: &mut Panel| {
            let _ = ctx.run_ui(Default::default(), |ui| {
                check.toggle(ui);
                check.show(ui);
            });
        };
        frame(&mut check);
        assert!(check.pending.is_none());
        let (tx, rx) = mpsc::channel();
        check.pending = Some(rx);
        tx.send(Ok("种子 42 · 未保存候选".into())).unwrap();
        frame(&mut check);
        assert!(check.summary.is_none());
        check.visible = true;
        frame(&mut check);
        assert_eq!(check.summary.as_deref(), Some("种子 42 · 未保存候选"));
        frame(&mut check);
        assert!(check.pending.is_none());
        let mut second = Panel::new("http://127.0.0.1", "other").unwrap();
        frame(&mut second);
        assert!(second.summary.is_none() && second.pending.is_none());
    }
}
