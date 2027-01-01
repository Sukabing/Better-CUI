//! 显式运行一次当前剪辑节点的完整输入。复用已有任务的序号、目录刷新、取消和标签
//! 路由。仅提交文档副本，不推进种子，不交换正式输出、当前选区或撤销历史。
use super::*;
use crate::video_edit::reference::{Need, Request};

impl App {
    /// 原片请求与普通运行共享队列上限。只重置目标控件，保留上游剪辑和所有接线。
    /// 执行图仅包含本分支，历史中则随附同一份可复现的临时画布。
    pub(super) fn request_reference(&mut self, e: &mut Editor) -> Result<()> {
        self.require_server()?;
        ensure!(crate::valid_server(&self.base), "请先连接后端");
        ensure!(
            !self.busy && self.gallery.video_request.is_none() && self.runs.len() < jobs::LIMIT,
            "请等待上一个请求完成"
        );
        ensure!(
            self.tabs.id() == e.tab
                && self.sub == e.scope
                && self.g()["nodes"][e.idx] == e.original,
            "原节点已变化，请重新打开编辑器"
        );
        let id = self
            .canvas
            .output_key(&e.original)
            .context("请从父图进入具体子图实例")?;
        let mut copy = self.doc.clone();
        let n = &mut graph_mut(&mut copy, e.scope)["nodes"][e.idx];
        video_edit::reset(n);
        prompt::sync_named(n, &self.catalog[text(&n["type"])]);
        let api = prompt::branch_inputs(&copy, &self.catalog, std::slice::from_ref(&id))?;
        let need = Need::from_api(&api, &self.catalog, &id)
            .context("没有可识别的视频来源，请检查连线及后端节点目录")?;
        ensure!(
            crate::video_edit::reference::passthrough(&api[&id]),
            "当前节点无法按完整原片执行"
        );
        let seq = self.serial + 1;
        self.gallery.video_request = Some(Request {
            seq,
            id: id.clone(),
            need,
            received: false,
        });
        e.waiting = Some(seq);
        e.error.clear();
        self.submit(copy, 1, true, false, vec![id]);
        Ok(())
    }

    /// 返回 Some 时继续走普通队列的登记与收尾。中间帧和上游输出不能覆盖工作流
    /// 画布；即使用户已关闭编辑器并切换标签，也只允许结果落到提交页的原片缓存。
    pub(in crate::app) fn reference_event(
        &mut self,
        ctx: &egui::Context,
        seq: u64,
        event: Event,
    ) -> Option<Event> {
        let req = self
            .gallery
            .video_request
            .as_mut()
            .filter(|r| r.seq == seq)?;
        match event {
            Event::Queued(_) => {
                // 当前批次固定为一次。取走副本，避免通用 Queued 回执修改种子。
                self.submitting = None;
                Some(event)
            }
            Event::Output(id, pixels, source, false) if req.id == id => {
                if source.video_tag.is_some_and(|t| t.passthrough())
                    && source.media.is_some_and(|m| {
                        m.video
                            && m.seconds > 0.
                            && m.seconds.is_finite()
                            && m.fps > 0.
                            && m.fps.is_finite()
                    })
                {
                    let tex = ctx.load_texture(
                        "video-reference",
                        egui::ImageData::Color(pixels),
                        egui::TextureOptions::LINEAR,
                    );
                    self.gallery.video_reference = Some((req.need.clone(), Arc::new(source), tex));
                    req.received = true;
                }
                None
            }
            Event::Progress(_, value, _) => {
                self.status = format!("正在生成原片预览   {:.0}%", 100. * value);
                None
            }
            Event::Finished(_) | Event::Error(_) => {
                let req = self.gallery.video_request.take()?;
                let outcome = match event {
                    Event::Finished(_) if req.received => Event::Finished("已载入原片预览".into()),
                    Event::Finished(msg) => Event::Error(format!("未取得完整视频 · {msg}")),
                    _ => event,
                };
                if let Some(mut e) = self.video_editor.take() {
                    // 序号跨标签唯一。后台回包不应越过用户后来打开的编辑页。
                    if e.waiting == Some(seq) {
                        e.waiting = None;
                        if let Event::Error(msg) = &outcome {
                            e.error = msg.clone();
                        } else if let Some((saved, source, tex)) = &self.gallery.video_reference
                            && saved.key == req.need.key
                            && self.g()["nodes"][e.idx] == e.original
                            && Need::resolve(&self.doc, &self.catalog, &req.id)
                                .is_some_and(|n| n.key == req.need.key)
                        {
                            e.player = Some(Player::new(source.clone(), 1280));
                            e.texture = Some(tex.clone());
                            e.source = Some(source.clone());
                            e.decoded = 0;
                            e.origin = "临时原片预览".into();
                            e.error.clear();
                            e.hold = None;
                            e.edge = None;
                        } else {
                            e.error = "视频来源已变化，未载入旧预览。".into();
                        }
                    }
                    self.video_editor = Some(e);
                }
                Some(outcome)
            }
            Event::Issues(_) | Event::Notification(_) => Some(event),
            _ => None,
        }
    }
}
