//! 隐藏窗口先显示原始媒体，再点真实的「打开工作流」或「打开执行图」按钮。只允许
//! 本地媒体和本地目录快照，避免把机器上的后端状态带入前端显存测量。
use super::*;
use egui::{Event as Input, Modifiers, PointerButton, RawInput};

pub(super) struct Replay {
    expected: V,
    label: &'static str,
    button: Option<Pos2>,
    // 依次移动、按下、释放。只发一次点击，失败不能重试掩盖问题。
    phase: usize,
    images: usize,
    graphs: usize,
    scheduled: bool,
    // 静音音频查看器仅生成一次波形，启动探测已分别强制采集 FFprobe 与 FFmpeg。
    // 视频还会在连续播放时启动解码器，仍须在窗口循环中取得独立样本。
    #[cfg(all(windows, feature = "metrics"))]
    software_video: bool,
}

impl App {
    /// 隐藏回放在播放阶段使用子进程时，不能以未采到任何读数当作零显存。
    #[cfg(all(windows, feature = "metrics"))]
    pub(crate) fn embedded_software_probe(&self) -> bool {
        self.embedded_probe
            .as_ref()
            .is_some_and(|r| r.software_video)
    }

    pub(crate) fn embedded_example(
        ctx: &egui::Context,
        path: &std::path::Path,
        catalog: V,
        execution: bool,
    ) -> Result<Self> {
        ensure!(embedded_source(path), "需要可承载工作流的本地媒体");
        let (expected, label) = if execution {
            (read_png_prompt(path)?, "打开执行图")
        } else {
            (read_data(path)?, "打开工作流")
        };
        let (poster, original) = crate::media::local_for_replay(path)?;
        #[cfg(all(windows, feature = "metrics"))]
        let software_video = !crate::media::internal_only()
            && (original.extension != "opus" || original.media.is_some_and(|m| m.video));
        let mut app = Self::new(empty_workflow(), None, String::new());
        app.event(ctx, Event::Catalog(catalog));
        app.event(
            ctx,
            Event::Output("6".into(), poster.into(), original, false),
        );
        app.open_viewer()?;
        app.embedded_probe = Some(Replay {
            expected,
            label,
            button: None,
            phase: 0,
            images: 0,
            graphs: 0,
            scheduled: false,
            #[cfg(all(windows, feature = "metrics"))]
            software_video,
        });
        Ok(app)
    }

    pub(crate) fn embedded_shapes(&mut self, shapes: &[egui::epaint::ClippedShape]) {
        let Some(replay) = &mut self.embedded_probe else {
            return;
        };
        if self.gallery.opened && self.gallery.blit.is_some() {
            replay.images += 1;
            // 根据实际排版找按钮，避免假设字体或窗口缩放。切换布局后的
            // 旧坐标不作下一次输入使用。
            replay.button = shapes.iter().find_map(|s| {
                if let egui::Shape::Text(t) = &s.shape
                    && t.galley.text() == replay.label
                {
                    let center = t.pos + t.galley.size() * 0.5;
                    return s.clip_rect.contains(center).then_some(center);
                }
                None
            });
        } else if self.geometry.as_ref().is_some_and(|g| !g.rects.is_empty()) && !shapes.is_empty()
        {
            replay.graphs += 1;
        }
    }

    pub(crate) fn embedded_input(&mut self, raw: &mut RawInput) -> Result<()> {
        let Some(replay) = &mut self.embedded_probe else {
            return Ok(());
        };
        if !replay.scheduled || replay.phase >= 3 {
            return Ok(());
        }
        let pos = replay.button.context("未绘制原图或工作流按钮不可见")?;
        raw.events.push(Input::PointerMoved(pos));
        if replay.phase > 0 {
            raw.events.push(Input::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: replay.phase == 1,
                modifiers: Modifiers::NONE,
            });
        }
        replay.phase += 1;
        Ok(())
    }

    pub(super) fn embedded_animate(&mut self, seconds: f32) {
        if let Some(replay) = &mut self.embedded_probe {
            replay.scheduled = seconds >= 4.;
        } else {
            self.animate_tabs(seconds);
        }
    }

    pub(super) fn verify_embedded_or_tabs(&self) -> Result<()> {
        let Some(replay) = &self.embedded_probe else {
            return self.verify_tabs();
        };
        ensure!(
            replay.images > 1
                && replay.graphs > 1
                && replay.phase == 3
                && self.tab_count() == 2
                && self.path.is_none()
                && self.saved.is_null()
                && self.serial == 0
                && self.base.is_empty(),
            "未完成原图到画布的只读回放"
        );
        verify_links(&self.doc)?;
        // 完整画布要逐字段保留布局和非执行分支。只有执行图的样例
        // 没有子图路径重命名，允许直接对照重新导出的参数与连接。
        if crate::api_import::is_api(&replay.expected) {
            let actual = prompt::export_graph(&self.doc, &self.catalog)?;
            ensure!(actual == replay.expected, "回放后执行图变化");
        } else {
            ensure!(self.doc == replay.expected, "回放后画布变化");
        }
        println!(
            "embedded_hidden=true image_frames={} canvas_frames={} nodes={} links={} tabs=2 export=match submitted=0",
            replay.images,
            replay.graphs,
            list(&self.doc["nodes"]).len(),
            list(&self.doc["links"]).len()
        );
        Ok(())
    }
}
