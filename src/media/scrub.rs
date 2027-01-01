//! 拖动时只解码最接近指针的单帧。每个播放器最多保留一个待交付请求，
//! 外部兼容管道仍等松手后再启动，避免指针移动不断创建进程。
use super::*;

/// 上次派发的时间和原片坐标。使用帧序号合并可变帧率下同一帧内的移动。
#[derive(Default)]
pub(super) struct Preview {
    last: Option<(Instant, usize, f64)>,
}

const INTERVAL: Duration = Duration::from_millis(80);

impl Player {
    /// 首次按下后停止旧的媒体时钟。只有同一原片连续播放才能在松手时复用设备。
    pub(super) fn scrub_to(&mut self, at: f64, ctx: &Context) {
        let start = self.scrub.is_none();
        if start {
            self.decoder = None;
            self.clock = None;
            self.scrub = Some(Preview::default());
            #[cfg(windows)]
            if self.playing && !self.muted && self.info.codec != Codec::Ffmpeg {
                if let Some(sink) = &self.audio {
                    sink.hold_silent();
                }
            } else {
                self.audio = None;
            }
            #[cfg(not(windows))]
            {
                self.audio = None;
            }
        }
        if start || self.at != at {
            self.at = at;
            ctx.request_repaint();
        }
    }

    /// Edge 的 video 滑轨在终点松手时按拖动前的播放意图恢复，与循环开关无关。
    /// 逐帧和导演台调用的 seek 仍使用末帧起点，只有进度条允许显示完整时长。
    pub(super) fn finish_scrub(&mut self, at: f64) {
        // 纯视频的媒体时钟在最后一张画面就可能已到终点。存在音轨时即使
        // 当前静音也要尊重完整时长，尤其不能在画面结束后跳过剩余旁白。
        let final_picture = !self.info.has_audio()
            && self.info.codec != Codec::Animation
            && self
                .source
                .frame_starts
                .last()
                .is_some_and(|&last| at >= last);
        if self.info.video && self.playing && (final_picture || at >= self.info.seconds) {
            self.seek(0.);
        } else {
            self.seek(at);
            if self.info.video && !self.playing && at >= self.info.seconds {
                self.at = self.info.seconds;
                self.origin = self.at;
            }
        }
    }

    /// 和正式播放共用 CPU 解码及帧表，但不推进时钟、播放帧数或循环计数。
    /// 松手直接丢弃在途请求。临时预览失败保留上次画面，最终定位仍正常报告错误。
    pub(super) fn preview_scrub(&mut self, ctx: &Context) {
        if !matches!(self.info.codec, Codec::OpenH264 | Codec::Animation) || !self.info.video {
            return;
        }
        let Some(index) = self.frame_index() else {
            return;
        };
        let last = self.scrub.as_ref().and_then(|s| s.last);
        if let Some((sent, previous, target)) = last {
            if let Some(video) = &mut self.decoder {
                // 轮询必须使用派发时的位置。向左拖动后用当前时间将永远等不到这帧。
                match video.poll(target) {
                    Ok(Some(image)) => {
                        self.backend = video.backend;
                        self.frame = Some(Arc::new(image));
                    }
                    Ok(None) if !video.done => {
                        ctx.request_repaint_after(Duration::from_millis(12));
                        return;
                    }
                    _ => {}
                }
                self.decoder = None;
            }
            if previous == index {
                return;
            }
            if let Some(delay) = INTERVAL.checked_sub(sent.elapsed()) {
                ctx.request_repaint_after(delay);
                return;
            }
        }
        self.scrub.as_mut().unwrap().last = Some((Instant::now(), index, self.video_position()));
        if let Ok(video) = decode::Video::for_player(self, ctx) {
            self.decoder = Some(video);
            ctx.request_repaint_after(Duration::from_millis(12));
        }
    }
}

/// 用实际绘出的轨道定位鼠标，普通回归与显式声卡验收走同一套按下、移动、松手。
#[cfg(test)]
pub(super) struct Pointer {
    pub ctx: Context,
    rail: egui::Rect,
}

#[cfg(test)]
impl Pointer {
    pub fn new(player: &mut Player) -> Self {
        let mut mouse = Self {
            ctx: Context::default(),
            rail: egui::Rect::NOTHING,
        };
        mouse.paint(player, vec![]);
        let output = mouse.paint(player, vec![]);
        mouse.rail = output
            .shapes
            .iter()
            .filter_map(|s| {
                if let egui::Shape::Rect(r) = &s.shape
                    && r.rect.width() > 100.
                    && r.rect.height() <= 10.
                {
                    return Some(r.rect);
                }
                None
            })
            .max_by(|a, b| a.width().total_cmp(&b.width()))
            .expect("未绘制进度条");
        mouse
    }

    fn paint(&self, player: &mut Player, events: Vec<egui::Event>) -> egui::FullOutput {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100., 120.),
            )),
            events,
            ..Default::default()
        };
        self.ctx.run_ui(raw, |ui| {
            ui.allocate_ui(egui::vec2(1080., 44.), |ui| player.controls(ui));
        })
    }

    pub fn send(&self, player: &mut Player, fraction: f32, down: Option<bool>) {
        let pos = self.rail.lerp_inside(egui::vec2(fraction, 0.5));
        let mut events = vec![egui::Event::PointerMoved(pos)];
        if let Some(pressed) = down {
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        player.update(&self.ctx);
        self.paint(player, events);
    }
}
