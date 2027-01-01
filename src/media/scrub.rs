//! 拖动时按显示帧号合并请求。H.264 共用一次定位得到的邻帧，动画按单帧合成。
//! 外部兼容管道仍等松手后再启动，避免指针移动不断创建进程。
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};

/// 限制的是已缩放的 CPU 像素，包含通道中尚未取走的画面。解码器自己的
/// 参考帧和播放器当前显示的画面另计。容量不足三张时仍走普通单帧定位。
const MAX_PIXELS_BYTES: usize = 64 * 1024 * 1024;
const MAX_FRAMES: usize = 8;

fn capacity(size: [usize; 2]) -> usize {
    let bytes = size[0]
        .saturating_mul(size[1])
        .saturating_mul(std::mem::size_of::<egui::Color32>());
    (MAX_PIXELS_BYTES / bytes.max(1)).min(MAX_FRAMES)
}

struct Picture {
    index: usize,
    image: Arc<ColorImage>,
    backend: &'static str,
}

/// 文件、参考帧和系统解码器只在工作线程上使用。工作线程跑完固定范围就退出，
/// 指针停住时只留下缩小的像素，不会在 MF 输出缓冲锁内等待下一次拖动。
struct Window {
    target: usize,
    sent: Instant,
    rx: Option<mpsc::Receiver<Picture>>,
    cancel: Arc<AtomicBool>,
    ready: Vec<Picture>,
    displayed: bool,
}

impl Drop for Window {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Window {
    fn request(
        source: &Original,
        index: usize,
        size: [usize; 2],
        count: usize,
        ctx: Context,
    ) -> Option<Self> {
        let cancel = Arc::new(AtomicBool::new(false));
        // 后台线程可能在窗口关闭后才退出。它只借用路径对应的文件句柄，
        // 不持有 TempPath 的所有权，否则进程退出会让整份视频副本留在临时目录。
        let path = source.path.to_path_buf();
        let start = *source.frame_starts.get(index)?;
        let worker = cancel.clone();
        let (tx, rx) = mpsc::sync_channel(count);
        let sent = Instant::now();
        std::thread::Builder::new()
            .name("preview-seek".into())
            .spawn(move || {
                let run = || -> Result<()> {
                    if worker.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    let file = std::fs::File::open(path)?;
                    if worker.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    avc::scrub_window(
                        file,
                        start,
                        index,
                        size,
                        count,
                        &worker,
                        |i, image, backend| {
                            if worker.load(Ordering::Relaxed) {
                                return false;
                            }
                            // 一次任务最多交付 count 张，不可能因 UI 未轮询而阻塞。
                            let frame = Picture {
                                index: i,
                                image: Arc::new(image),
                                backend,
                            };
                            if tx.try_send(frame).is_err() {
                                return false;
                            }
                            if i == index {
                                ctx.request_repaint();
                            }
                            true
                        },
                    )
                };
                // 目标未交付就断开时由界面回退到普通单帧请求，松手后重新执行精确定位。
                let _ = run();
                drop(tx);
                if !worker.load(Ordering::Relaxed) {
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Self {
            target: index,
            sent,
            rx: Some(rx),
            cancel,
            ready: Vec::with_capacity(count),
            displayed: false,
        })
    }

    fn drain(&mut self) {
        while let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(frame) => self.ready.push(frame),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => self.rx = None,
            }
        }
    }

    fn poll(&mut self, index: usize, ctx: &Context) -> Option<&Picture> {
        self.drain();
        if self.rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(12));
        }
        // 连续快速移动时允许刚完成的派发目标先显示一次，以免画面始终静止。
        // 一旦交付过新指针指向的缓存帧，就不允许迟到的旧目标再覆盖。
        let hit = self.ready.iter().find(|f| f.index == index).or_else(|| {
            self.ready
                .iter()
                .find(|f| !self.displayed && f.index == self.target)
        });
        self.displayed |= hit.is_some();
        hit
    }
}

/// 上次派发的时间和原片坐标。使用帧序号合并可变帧率下同一帧内的移动。
#[derive(Default)]
pub(super) struct Preview {
    last: Option<(Instant, usize, f64)>,
    window: Option<Window>,
    single_only: bool,
    #[cfg(test)]
    dispatched: usize,
}

impl Preview {
    #[cfg(test)]
    pub(super) fn pending(&self) -> bool {
        self.window.as_ref().is_some_and(|w| w.rx.is_some())
    }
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
            // 暂停时可把缓存中的精确目标直接交给查看器；先取出，再按 seek
            // 钳位后的最终位置查找。连续播放仍要从目标重建预测参考和声音时钟。
            let paused = if self.playing {
                None
            } else {
                self.scrub.take().and_then(|s| s.window)
            };
            self.seek(at);
            if self.info.video && !self.playing && at >= self.info.seconds {
                self.at = self.info.seconds;
                self.origin = self.at;
            }
            if let Some(mut window) = paused
                && let Some(index) = self.frame_index()
            {
                window.drain();
                if let Some(exact) = window.ready.iter().find(|entry| entry.index == index) {
                    self.frame = Some(exact.image.clone());
                    self.backend = exact.backend;
                    self.waiting = false;
                    self.frames += 1;
                }
            }
        }
    }

    /// 已有的画面立即可用，只有发起新一轮解码才需要限流。一次只能有一个
    /// 待收取的窗口，换窗口前释放其像素，避免快速拖动把缓存叠加起来。
    fn preview_avc(&mut self, ctx: &Context, index: usize) -> bool {
        let size = avc::scaled(self.info, self.edge);
        let count = capacity(size).min(self.source.frame_starts.len());
        let preview = self.scrub.as_mut().unwrap();
        if preview.single_only || count < 3 {
            return false;
        }
        if let Some(window) = &mut preview.window {
            if let Some(frame) = window.poll(index, ctx) {
                self.backend = frame.backend;
                self.frame = Some(frame.image.clone());
                if frame.index == index {
                    return true;
                }
            }
            if window.rx.is_some() {
                return true;
            }
            if window.target == index {
                preview.window = None;
                preview.single_only = true;
                return false;
            }
            if let Some(delay) = INTERVAL.checked_sub(window.sent.elapsed()) {
                ctx.request_repaint_after(delay);
                return true;
            }
        }
        preview.window = None;
        preview.window = Window::request(&self.source, index, size, count, ctx.clone());
        if preview.window.is_none() {
            preview.single_only = true;
            return false;
        }
        #[cfg(test)]
        {
            preview.dispatched += 1;
        }
        ctx.request_repaint_after(Duration::from_millis(12));
        true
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
        if self.info.codec == Codec::OpenH264 && self.preview_avc(ctx, index) {
            return;
        }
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

/// 从同步点连续解码，逐像素对照正向、反向、回访和跨 GOP 的定位结果。
#[cfg(all(test, windows, feature = "metrics"))]
#[test]
#[ignore = "仅使用 mux_sync.py 的 4K 测试成片"]
fn adjacent_frames() -> Result<()> {
    let path = std::path::PathBuf::from(std::env::var_os("BETTER_CUI_DEVICE_MUX").unwrap());
    ensure!(internal_only() && path.ends_with("result.mp4"));
    let (_, original) = local(&path)?;
    let mut p = Player::new(Arc::new(original), 1920);
    ensure!(p.info.size == [3840, 2160] && p.source.frame_starts.len() == 1500);
    p.playing = false;
    let ctx = Context::default();
    let mut meter = crate::metrics::Meter::new()?;
    let mut reference = std::collections::BTreeMap::new();
    let wanted = [
        1079, 1078, 1077, 1078, 1079, 1080, 1081, 1082, 1081, 1080, 1079,
    ];
    let mut index = 960usize;
    avc::play(
        std::fs::File::open(&path)?,
        None,
        false,
        40.,
        [1920, 1080],
        &std::sync::atomic::AtomicBool::new(false),
        |(_, frame, backend)| {
            if wanted.contains(&index) {
                reference.insert(index, (frame, backend));
            }
            index += 1;
            index <= 1082
        },
    )?;
    let mut costs = vec![];
    for target in wanted {
        let before = p.frame.clone();
        let start = Instant::now();
        p.scrub_to((target as f64 + 0.1) / 24., &ctx);
        loop {
            p.update(&ctx);
            meter.sample()?;
            if p.frame
                .as_ref()
                .is_some_and(|f| before.as_ref().is_none_or(|b| !Arc::ptr_eq(f, b)))
            {
                break;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(15),
                "定位超时 {target}"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        let ms = start.elapsed().as_secs_f64() * 1000.;
        let (expected, backend) = &reference[&target];
        ensure!(
            p.backend == *backend && p.frame.as_ref().unwrap().pixels() == expected.pixels(),
            "帧 {target} 与顺序解码不符"
        );
        ensure!(p.clock.is_none() && p.audio.is_none() && p.frames == 0);
        println!("target={target} backend={backend} latency_ms={ms:.2}");
        costs.push(ms);
    }
    meter.report()?;
    let state = p.scrub.as_ref().unwrap();
    let window = state.window.as_ref().unwrap();
    ensure!(state.dispatched == 1 && window.ready.len() <= MAX_FRAMES);
    let bytes = window
        .ready
        .iter()
        .map(|f| std::mem::size_of_val(f.image.pixels()))
        .sum::<usize>();
    ensure!(bytes <= MAX_PIXELS_BYTES);
    println!("windows={} resident={bytes}", state.dispatched);
    let current = p.frame.clone().unwrap();
    p.finish_scrub(p.position());
    ensure!(!p.waiting && p.decoder.is_none() && p.scrub.is_none() && p.frames == 1);
    ensure!(Arc::ptr_eq(&current, p.frame.as_ref().unwrap()));
    println!("paused_release=exact");
    // 直接结束进程的专项不能靠系统稍后帮忙回收命名临时文件。
    let copy = p.source.path.to_path_buf();
    ensure!(copy != path && Arc::strong_count(&p.source) == 1);
    drop(p);
    ensure!(
        !copy.try_exists()? && path.is_file(),
        "拖动结束未清理临时副本"
    );
    println!("scrub_copy=released");
    let cold = costs.remove(0);
    costs.sort_by(f64::total_cmp);
    println!(
        "adjacent=10 pixels=match cold_ms={cold:.2} median_ms={:.2} max_ms={:.2}",
        (costs[4] + costs[5]) / 2.,
        costs[9]
    );
    Ok(())
}

#[test]
fn bounded_scrub_and_late_target() {
    assert_eq!(capacity([1920, 1080]), 8);
    assert_eq!(capacity([2560, 1440]), 4);
    assert_eq!(capacity([3840, 2160]), 2);
    assert_eq!(capacity([usize::MAX, usize::MAX]), 0);
    let ctx = Context::default();
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::sync_channel(3);
    let mut window = Window {
        target: 3,
        sent: Instant::now(),
        rx: Some(rx),
        cancel: cancel.clone(),
        ready: vec![],
        displayed: false,
    };
    let send = |index| {
        tx.try_send(Picture {
            index,
            backend: "test",
            image: Arc::new(ColorImage::filled([1, 1], C::WHITE)),
        })
        .is_ok()
    };
    // 请求 3 后马上倒拖到 2，随后转向尚未到来的 4。不能在中间闪回 3。
    assert!(send(2));
    assert_eq!(window.poll(2, &ctx).unwrap().index, 2);
    assert!(send(3));
    assert!(window.poll(4, &ctx).is_none());
    assert!(send(4));
    assert_eq!(window.poll(4, &ctx).unwrap().index, 4);
    assert_eq!(window.poll(3, &ctx).unwrap().index, 3);
    drop(window);
    assert!(cancel.load(Ordering::Relaxed) && !send(5));
}
