//! 本地文件、节点输出和历史任务共用混流入口。任务归窗口持有，退出查看器后仍可取消。
use super::{Original, ViewerAction};
use crate::media::mux::{Companion, Container, Job};
use anyhow::{Result, ensure};
use egui::Ui;
use std::{sync::Arc, time::Duration};

pub(super) fn menu(ui: &mut Ui, source: &Arc<Original>) -> Option<ViewerAction> {
    let companion = Companion::for_source(source)?;
    let mut action = None;
    ui.add_enabled_ui(!crate::media::internal_only(), |ui| {
        ui.menu_button("音视频混流", |ui| {
            ui.label(match companion {
                Companion::Video => "选择本地原片，用当前音频替换原音轨",
                Companion::Audio => "选择本地音频，替换当前视频的原音轨",
            });
            ui.weak("复制画面，音频从片头开始，过短补静音，过长截断");
            ui.weak("使用本机 FFmpeg，另存新文件，不保留工作流标签");
            ui.separator();
            for (label, format) in [("导出 MP4…", Container::Mp4), ("导出 MKV…", Container::Mkv)]
            {
                if ui.button(label).clicked() {
                    action = Some(ViewerAction::Mux(source.clone(), format));
                    ui.close();
                }
            }
        })
        .response
        .on_disabled_hover_text("当前已禁用外部工具，混流需要 FFmpeg");
    });
    action
}

#[derive(Default)]
pub(crate) struct Export {
    job: Option<Job>,
    notice: String,
}

impl Export {
    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    pub fn start(&mut self, source: Arc<Original>, format: Container) -> Result<()> {
        ensure!(!self.running(), "已有混流任务，请等待完成或先取消");
        let kind =
            Companion::for_source(&source).ok_or_else(|| anyhow::anyhow!("缺少音视频原件"))?;
        let title = match kind {
            Companion::Video => "选择原片视频",
            Companion::Audio => "选择替换音频",
        };
        let Some(other) = rfd::FileDialog::new()
            .set_title(title)
            .add_filter(title, kind.extensions())
            .pick_file()
        else {
            return Ok(());
        };
        let ext = format.extension();
        let Some(destination) = rfd::FileDialog::new()
            .set_title("混流另存为新文件")
            .add_filter("混流视频", &[ext])
            .set_file_name(format!("ComfyUI_mux.{ext}"))
            .save_file()
        else {
            return Ok(());
        };
        self.notice.clear();
        self.job = Some(Job::start(source, &other, destination, format)?);
        Ok(())
    }

    pub fn show(&mut self, ui: &mut Ui) {
        if let Some(job) = &mut self.job {
            match job.poll() {
                Ok(false) => ui.ctx().request_repaint_after(Duration::from_millis(100)),
                result => {
                    self.notice = match result {
                        Ok(_) => format!("混流已保存到 {}", job.destination.display()),
                        Err(err) => format!("{err:#}"),
                    };
                    self.job = None;
                }
            }
        }
        if self.job.is_none() && self.notice.is_empty() {
            return;
        }
        egui::Panel::top("mux export").show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(job) = &self.job {
                    ui.spinner();
                    if ui.button("取消混流").clicked() {
                        self.job = None;
                        self.notice = "已取消混流".into();
                    } else {
                        let text = format!("正在混流到 {}", job.destination.display());
                        ui.add(egui::Label::new(&text).truncate())
                            .on_hover_text(text);
                    }
                } else if ui.button("关闭").clicked() {
                    self.notice.clear();
                } else {
                    ui.add(egui::Label::new(&self.notice).truncate())
                        .on_hover_text(&self.notice);
                }
            });
        });
    }
}
