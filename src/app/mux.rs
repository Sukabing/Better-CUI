//! 本地混流不依赖画布或连接。选择与提交分开，后台任务只持有路径和选项。
//! 弹窗在处理时保持打开，用户可以看到最终成功或错误，不会重复触发导出。
use super::*;
use crate::media::mux::{Options, write_with_cancel};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
pub(super) struct Dialog {
    paths: [PathBuf; 3],
    options: Options,
    error: String,
    cancel: Arc<AtomicBool>,
    task: Option<std::thread::JoinHandle<Result<()>>>,
}

impl Drop for Dialog {
    fn drop(&mut self) {
        // 窗口可能被系统关闭。等待子进程结束，保证目标发布或临时文件回收。
        if let Some(task) = self.task.take() {
            self.cancel.store(true, Ordering::Relaxed);
            let _ = task.join();
        }
    }
}

impl Dialog {
    pub(super) fn busy(&self) -> bool {
        self.task.is_some()
    }

    fn pick(&mut self, i: usize) {
        let picker = rfd::FileDialog::new();
        let path = match i {
            0 => picker
                .add_filter("视频", &["mp4", "mov", "m4v", "mkv", "webm"])
                .pick_file(),
            1 => picker
                .add_filter(
                    "音轨",
                    &[
                        "wav", "flac", "mp3", "aac", "m4a", "ogg", "opus", "mp4", "mov", "mkv",
                        "webm",
                    ],
                )
                .pick_file(),
            _ => picker
                .add_filter("MP4", &["mp4"])
                .set_file_name("合成.mp4")
                .save_file(),
        };
        if let Some(path) = path {
            self.paths[i] = path;
            self.error.clear();
        }
    }
}

impl App {
    pub(super) fn mux_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.mux.take() else {
            return;
        };
        if dialog.task.as_ref().is_some_and(|t| t.is_finished()) {
            let job = dialog.task.take().unwrap();
            match job
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("混流线程异常退出")))
            {
                Ok(()) => {
                    self.status = format!("已合成 · {}", dialog.paths[2].display());
                    return;
                }
                Err(e) => dialog.error = format!("{e:#}"),
            }
        }
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("mux-local")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 56.).clamp(295., 530.));
            ui.heading("合并视频与音轨");
            ui.weak("本机 FFmpeg 复制视频码流，新音轨编码为 AAC。文件不会上传。");
            ui.separator();
            ui.add_enabled_ui(!dialog.busy(), |ui| {
                for (i, label) in ["选择视频", "选择音轨", "输出 MP4"].into_iter().enumerate()
                {
                    ui.horizontal(|ui| {
                        if ui.button(label).clicked() {
                            dialog.pick(i);
                        }
                        let path = &dialog.paths[i];
                        let file = path.file_name().unwrap_or_default().to_string_lossy();
                        ui.add(
                            egui::Label::new(if file.is_empty() { "未选择" } else { &file })
                                .truncate(),
                        )
                        .on_hover_text(path.display().to_string());
                    });
                }
                ui.add_space(6.);
                ui.checkbox(
                    &mut dialog.options.keep_original,
                    "将视频中的原声保留为可切换的第二音轨",
                );
                ui.checkbox(
                    &mut dialog.options.fit_audio,
                    "按视频长度裁切新音轨或在末尾补静音",
                );
                if !dialog.options.fit_audio {
                    ui.weak("音画时长相差超过 0.1 秒时停止导出。");
                }
                if !dialog.error.is_empty() {
                    ui.colored_label(C::LIGHT_RED, &dialog.error);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let ready = dialog.paths.iter().all(|p| !p.as_os_str().is_empty());
                    if ui.add_enabled(ready, Button::new("导出新视频")).clicked() {
                        dialog.error.clear();
                        let [video, audio, out] = dialog.paths.clone();
                        let options = dialog.options;
                        dialog.cancel = Arc::default();
                        let cancel = dialog.cancel.clone();
                        dialog.task = Some(std::thread::spawn(move || {
                            write_with_cancel(&video, &audio, &out, options, false, &cancel)
                        }));
                    }
                    close = ui.button("关闭").clicked();
                });
            });
            if dialog.busy() {
                ui.horizontal(|ui| {
                    if dialog.cancel.load(Ordering::Relaxed) {
                        ui.label("正在取消并清理临时文件…");
                    } else {
                        ui.label("正在处理…");
                        if ui.button("取消导出").clicked() {
                            dialog.cancel.store(true, Ordering::Relaxed);
                        }
                    }
                });
                ctx.request_repaint_after(Duration::from_millis(80));
            }
        });
        if dialog.busy() || !(close || modal.should_close()) {
            self.mux = Some(dialog);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{gesture, text_control, tick};

    #[test]
    fn mux_dialog_can_cancel_busy_worker_and_close() {
        let mut app = App::new(
            serde_json::json!({"nodes":[],"links":[]}),
            None,
            String::new(),
        );
        let mut dialog = Dialog::default();
        let cancel = dialog.cancel.clone();
        // 不启动真实编码器，模拟正在等待管道的导出线程，避免用时间猜测 UI 时序。
        let (tx, rx) = std::sync::mpsc::channel();
        dialog.task = Some(std::thread::spawn(move || {
            let _ = rx.recv_timeout(Duration::from_secs(5));
            anyhow::bail!("已取消混流")
        }));
        app.mux = Some(dialog);
        let ctx = egui::Context::default();
        for _ in 0..4 {
            tick(&ctx, &mut app, vec![]);
        }
        let pos = text_control(&ctx, &mut app, "取消导出", 320.);
        gesture(&ctx, &mut app, pos, pos);
        assert!(cancel.load(Ordering::Relaxed));
        tx.send(()).unwrap();
        while !app
            .mux
            .as_ref()
            .unwrap()
            .task
            .as_ref()
            .unwrap()
            .is_finished()
        {
            std::thread::yield_now();
        }
        for _ in 0..4 {
            tick(&ctx, &mut app, vec![]);
        }
        assert!(!app.mux.as_ref().unwrap().busy());
        let pos = text_control(&ctx, &mut app, "关闭", 320.);
        gesture(&ctx, &mut app, pos, pos);
        assert!(app.mux.is_none());
    }
}
