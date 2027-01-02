//! 音视频预览与静态图共用原文件缓存与 CPU 合成器。优先在进程内解码 H.264，
//! 帧调度、暂停、选帧、循环、波形和所有可见控件均在 Rust 中实现。
mod aac;
mod animation;
mod audio;
#[cfg(test)]
pub(crate) use audio::samples as test_pcm;
mod avc;
pub(crate) use avc::scan_avc;
mod decode;
pub(crate) use decode::mux;
mod scrub;
mod stretch;
use stretch::Speed;
mod timeline;
mod tracks;
use tracks::Tracks;
#[cfg(test)]
mod timing_tests;
use crate::gallery::Original;
use anyhow::{Result, ensure};
use egui::{Color32 as C, ColorImage, Context, Key, Ui};
use std::{
    io::{Read, Write},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

/// 首帧或音频波形所用的解码器，诊断时区分进程内与外部程序。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    OpenH264,
    Animation,
    Symphonia,
    Ffmpeg,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Info {
    pub size: [usize; 2],
    tracks: Tracks,
    pub video: bool,
    pub seconds: f64,
    pub fps: f64,
    pub variable: bool,
    pub codec: Codec,
}
impl Info {
    pub fn has_audio(self) -> bool {
        self.tracks.count > 0
    }

    /// 画面结束后还可能有配音。列表、查看器和进度条共用同一预览时长。
    pub fn preview_seconds(self) -> f64 {
        self.seconds.max(self.tracks.end)
    }

    /// 用原始像素数决定连续播放是否值得分段预读，横竖屏沿用同一阈值。
    /// 所有尺寸暂停时均释放管道。
    fn large_avc(self) -> bool {
        self.codec == Codec::OpenH264 && self.size[0] * self.size[1] >= 3840 * 2160
    }
}
/// 仅将这些扩展名交给媒体解码器，后端的格式字段不参与命令构造。
pub fn extension(name: &str) -> Option<&'static str> {
    let ext = Path::new(name).extension()?.to_str()?;
    [
        "mp4", "m4v", "webm", "mov", "mkv", "avi", "gif", "webp", "apng", "flac", "wav", "mp3",
        "m4a", "ogg", "opus", "aac",
    ]
    .into_iter()
    .find(|s| s.eq_ignore_ascii_case(ext))
}
/// 显存验收时可完全禁用外部解码器。声音和主画面必须遵循同一设置。
pub(super) fn internal_only() -> bool {
    std::env::var_os("BETTER_CUI_INTERNAL_ONLY").as_deref() == Some(std::ffi::OsStr::new("1"))
}
/// 用户明确选择的本地文件。对静态图保留源字节，以便导出时保留
/// workflow、prompt 和透明度；预览不上传文件，也不根据元数据执行节点。
/// PNG/JPEG 只走受限的 Rust 图片解码器。WebP 沿用静态/动画分流。
pub fn local(path: &Path) -> Result<(ColorImage, Original)> {
    local_impl(path, decode::Startup::Normal)
}

/// 只对隐藏回放的这一次读取开启启动采样。避免全局开关误测其他窗口或并发预览。
pub(crate) fn local_for_replay(path: &Path) -> Result<(ColorImage, Original)> {
    local_impl(path, decode::Startup::Replay)
}

fn local_impl(path: &Path, startup: decode::Startup) -> Result<(ColorImage, Original)> {
    let file = std::fs::File::open(path)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if extension(&name).is_some() {
        return read_impl(&name, file, 640, internal_only(), startup);
    }
    // 和工作流读取共用 128 MiB 上限。实际读入也做限制，防止文件在读取期间增长。
    const LIMIT: u64 = 128 << 20;
    ensure!(file.metadata()?.len() <= LIMIT, "本地图片超过 128 MiB");
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "本地图片超过 128 MiB");
    let (poster, size) = crate::backend::decode_scaled(&bytes, 2048)?;
    Ok((poster, Original::store(&bytes, size)?))
}

pub fn read(name: &str, reader: impl Read) -> Result<(ColorImage, Original)> {
    read_with_edge(name, reader, 640)
}

/// 静态 WebP 和同批次 PNG/JPEG 使用相同缩略图预算。动图仍按播放器的
/// 独立首帧上限解码，防止单次请求使整批原尺寸像素常驻。
pub(crate) fn read_with_edge(
    name: &str,
    reader: impl Read,
    static_edge: u32,
) -> Result<(ColorImage, Original)> {
    read_impl(
        name,
        reader,
        static_edge,
        internal_only(),
        decode::Startup::Normal,
    )
}

/// H3 需要进程内解码器的显示时间表。即使安装了兼容工具，也不要为
/// 不支持的编码启动外部播放器或把其平均帧率误作精确的帧表。
pub(crate) fn read_avc(name: &str, reader: impl Read) -> Result<(ColorImage, Original)> {
    ensure!(
        matches!(extension(name), Some("mp4" | "mov" | "m4v")),
        "需要 H.264 MP4 视频"
    );
    read_impl(name, reader, 640, true, decode::Startup::Normal)
}

fn read_impl(
    name: &str,
    reader: impl Read,
    static_edge: u32,
    native_only: bool,
    startup: decode::Startup,
) -> Result<(ColorImage, Original)> {
    cache(name, reader)?.decode(static_edge, native_only, startup)
}

/// 在可读工作流的素材上先查元数据。缓存对象独占临时文件；仅预览或拷贝到输入
/// 时才消费它进行解码，避免因缺少播放组件而拒绝本来可离线恢复的图。
pub(crate) struct Cached {
    pub(crate) path: tempfile::TempPath,
    pub(crate) extension: &'static str,
}

pub(crate) fn cache(name: &str, reader: impl Read) -> Result<Cached> {
    let extension = extension(name).ok_or_else(|| anyhow::anyhow!("不支持的媒体后缀"))?;
    // 不把整个视频放入内存，先完整落盘再开放选帧和原文件导出。
    let mut tmp = tempfile::Builder::new()
        .suffix(&format!(".{extension}"))
        .tempfile()?;
    let limit = if matches!(extension, "gif" | "webp") {
        64_u64 << 20
    } else {
        1_u64 << 30
    };
    let n = std::io::copy(&mut reader.take(limit + 1), &mut tmp)?;
    ensure!(n > 0 && n <= limit, "媒体为空或超过当前格式大小上限");
    tmp.flush()?;
    Ok(Cached {
        path: tmp.into_temp_path(),
        extension,
    })
}

impl Cached {
    pub(crate) fn preview(self, edge: u32) -> Result<(ColorImage, Original)> {
        self.decode(edge, internal_only(), decode::Startup::Normal)
    }

    fn decode(
        self,
        static_edge: u32,
        native_only: bool,
        startup: decode::Startup,
    ) -> Result<(ColorImage, Original)> {
        let Cached { path, extension } = self;
        if extension == "webp" && !animation::webp_is_animated(&path)? {
            let (poster, size) =
                crate::backend::decode_scaled(&std::fs::read(&path)?, static_edge)?;
            return Ok((
                poster,
                Original {
                    video_tag: None,
                    path,
                    size,
                    extension,
                    media: None,
                    frame_starts: vec![],
                },
            ));
        }
        let mut frame_starts = vec![];
        let native = match extension {
            "gif" | "webp" => {
                let (info, poster, times) = animation::poster(&path, extension == "webp")?;
                frame_starts = times;
                Some(Ok((info, poster)))
            }
            "mp4" | "m4v" | "mov" => Some(avc::poster(&path).map(|(info, poster, times)| {
                frame_starts = times;
                (info, poster)
            })),
            "flac" | "wav" | "mp3" | "m4a" | "ogg" | "aac" => Some(audio::poster(&path)),
            _ => None,
        };
        let (info, poster) = if let Some(Ok(pair)) = native {
            pair
        } else {
            if native_only {
                let reason = native
                    .and_then(Result::err)
                    .map_or_else(|| format!("不支持 .{extension}"), |e| format!("{e:#}"));
                anyhow::bail!("已禁用外部解码器 · {reason}");
            }
            let (info, times) = startup.probe(&path)?;
            frame_starts = times;
            (info, startup.poster(&path, info, !frame_starts.is_empty())?)
        };
        Ok((
            poster,
            Original {
                video_tag: None,
                path,
                size: info.size,
                extension,
                media: Some(info),
                frame_starts,
            },
        ))
    }
}
fn time(s: f64) -> String {
    let ticks = (s * 100.).round() as u64;
    format!(
        "{:02}:{:02}.{:02}",
        ticks / 6000,
        ticks / 100 % 60,
        ticks % 100
    )
}
impl Info {
    pub fn label(self) -> String {
        if self.video {
            format!(
                "视频   {}   ·   {}{:.2} fps",
                time(self.preview_seconds()),
                if self.variable {
                    "变帧率 · 平均 "
                } else {
                    ""
                },
                self.fps
            )
        } else {
            format!("音频   {}", time(self.seconds))
        }
    }
}

/// 只在诊断构建中记录交付间隔；不持有像素或时间序列。循环边界和首次
/// 出图分开计时，避免把大量重复绘制误算成视频帧。单位为毫秒。
#[cfg(all(windows, feature = "metrics"))]
#[derive(Default)]
struct Cadence {
    first_request: Option<Instant>,
    first_ms: f64,
    previous: Option<(Instant, usize, f64, f64)>,
    max_overrun_ms: f64,
    max_buffering_ms: f64,
    slow: usize,
    max_ms: f64,
    loop_ms: f64,
}
#[cfg(all(windows, feature = "metrics"))]
impl Cadence {
    /// 时长按上一张图实际应显示的区间计算。VFR 的长保持不是卡顿，
    /// 而短帧错过截止时间也不能被较低的平均帧率掩盖。
    fn delivered(&mut self, now: Instant, n: usize, hold: f64, buffered: f64) {
        if let Some((last, prev, expected, before)) =
            self.previous.replace((now, n, hold, buffered))
        {
            let delta = now.duration_since(last).as_secs_f64() * 1000.;
            if n != prev {
                self.loop_ms = self.loop_ms.max(delta);
            } else {
                self.max_ms = self.max_ms.max(delta);
                self.max_overrun_ms = self.max_overrun_ms.max(delta - expected * 1000.);
                self.max_buffering_ms = self.max_buffering_ms.max((buffered - before) * 1000.);
                self.slow += usize::from(delta > 1500. * expected);
            }
        } else if let Some(start) = self.first_request {
            self.first_ms = now.duration_since(start).as_secs_f64() * 1000.;
        }
    }
}

/// 历史任务翻页时只复制播放参数。不可持有原文件、像素、解码队列或声卡。
/// 不记录 playing，用户回看时停在上次位置，避免在后台或翻页时突然发声。
#[derive(Clone, Copy)]
pub(crate) struct VideoBookmark {
    info: Info,
    frames: usize,
    at: f64,
    speed: Speed,
    track: usize,
    volume: u8,
    muted: bool,
    looping: bool,
}

/// 暂停时保留当前画面。顺序播放和每一次跳转都有各自的管道，旧管道
/// 的迟到帧无法覆盖跳转结果。音频启用后以声卡样本为时钟，Windows 按
/// 已离开 WASAPI 缓冲区的帧数推进，其他平台按提交帧数推进。
pub struct Player {
    /// 暂停和片尾会释放管道，仍需记住最后一张画面的实际来源。
    backend: &'static str,
    decoder: Option<decode::Video>,
    audio: Option<audio::Sink>,
    audio_worker: Option<audio::Worker>,
    source: Arc<Original>,
    info: Info,
    pub frame: Option<Arc<ColorImage>>,
    pub playing: bool,
    looping: bool,
    muted: bool,
    // 任务音视频均按百分比调节。仅纯音频提供展开波形的首尾跳转控件。
    job_controls: bool,
    track: usize,
    volume: u8,
    speed: Speed,
    at: f64,
    origin: f64,
    clock: Option<Instant>,
    waiting: bool,
    scrub: Option<scrub::Preview>,
    edge: usize,
    pub error: String,
    frames: usize,
    loops: usize,
    #[cfg(all(windows, feature = "metrics"))]
    cadence: Cadence,
    buffered: f64,
    late: f64,
    #[cfg(all(windows, feature = "metrics"))]
    observed_child: bool,
}
impl Player {
    #[cfg(all(windows, feature = "metrics"))]
    pub fn video_child(&mut self) -> Result<Option<(crate::metrics::Decoder<'_>, bool)>> {
        let child = match &mut self.decoder {
            Some(d) => d.child()?,
            None => None,
        };
        self.observed_child |= child.is_some();
        Ok(child.map(|child| (child, self.waiting)))
    }
    pub fn new(source: Arc<Original>, edge: usize) -> Self {
        let mut info = source.media.expect("媒体播放器只接收已探测的文件");
        // 仅预览采用容器播放时长。视频帧率、导演分段和模型的输入时长仍由画面决定。
        info.seconds = info.preview_seconds();
        Self {
            decoder: None,
            backend: if info.video {
                "pending"
            } else if info.codec == Codec::Symphonia {
                "in_process_symphonia"
            } else {
                "ffmpeg_cpu"
            },
            audio: None,
            audio_worker: None,
            source,
            info,
            frame: None,
            playing: true,
            looping: true,
            muted: true,
            job_controls: false,
            track: info.tracks.default,
            volume: 10,
            speed: Speed::Normal,
            at: 0.,
            origin: 0.,
            clock: None,
            waiting: true,
            scrub: None,
            edge,
            error: String::new(),
            frames: 0,
            loops: 0,
            #[cfg(all(windows, feature = "metrics"))]
            cadence: Cadence::default(),
            buffered: 0.,
            late: 0.,
            #[cfg(all(windows, feature = "metrics"))]
            observed_child: false,
        }
    }
    /// 原版任务结果的音视频控件默认等待用户播放。保留 waiting 以解码暂停首帧，
    /// prepare_audio 只有在 playing 为真时才允许开设备。动图按原来的静音循环展示。
    pub(crate) fn job_result(source: Arc<Original>, edge: usize) -> Self {
        let mut player = Self::new(source, edge);
        if !player.is_animation() {
            player.playing = false;
            player.looping = false;
            player.muted = false;
            player.job_controls = true;
            player.volume = 100;
        }
        player
    }

    fn is_animation(&self) -> bool {
        matches!(self.source.extension, "gif" | "webp" | "apng")
            || self.info.codec == Codec::Animation
    }

    /// 只有原版任务弹层中的 ResultVideo 参与翻页复用。动图和纯音频独立处理。
    pub(crate) fn video_bookmark(&self) -> Option<VideoBookmark> {
        (self.job_controls && self.info.video).then_some(VideoBookmark {
            info: self.info,
            frames: self.source.frame_starts.len(),
            at: self.at.clamp(0., self.info.seconds),
            speed: self.speed,
            track: self.track,
            volume: self.volume,
            muted: self.muted,
            looping: self.looping,
        })
    }

    /// 仅在新建的暂停播放器首次 update 之前调用。原件是重新下载的，时间表长度、
    /// 音轨结构或画面信息改变时不沿用旧参数。与暂停拖动一样允许停在媒体终点；
    /// video_position 会把解码请求限制在最后一帧，不把时间条退回到该帧的起点。
    pub(crate) fn restore_video(&mut self, mark: VideoBookmark) {
        debug_assert!(
            !self.playing && self.waiting && self.decoder.is_none() && self.audio.is_none()
        );
        if self.info != mark.info || self.source.frame_starts.len() != mark.frames {
            return;
        }
        self.at = mark.at;
        self.origin = mark.at;
        self.speed = mark.speed;
        self.track = mark.track;
        self.volume = mark.volume;
        self.muted = mark.muted;
        self.looping = mark.looping;
    }

    /// 导演台按逻辑帧映射接管循环，不能让普通播放器自动展示已被裁掉的片头。
    pub(crate) fn timeline(source: Arc<Original>) -> Self {
        let mut player = Self::new(source, 640);
        player.looping = false;
        player.info.seconds = player.source.media.unwrap().seconds;
        player
    }
    /// 仅供本地全片测量。窗口开始计时前由独立文件句柄定位末帧，随后按日常播放
    /// 的缩放和预读规则从头播放一次，防止只凭播放时钟到达片尾就判定成功。
    pub(crate) fn measure_once(source: Arc<Original>) -> Result<(Self, ColorImage)> {
        let mut player = Self::new(source, 1920);
        ensure!(
            player.info.codec == Codec::OpenH264,
            "全片测量需要进程内 H.264 视频"
        );
        player.looping = false;
        let last = player
            .source
            .frame_starts
            .last()
            .copied()
            .ok_or_else(|| anyhow::anyhow!("缺少帧表"))?;
        let mut expected = None;
        avc::stream(
            std::fs::File::open(&player.source.path)?,
            None,
            false,
            last,
            avc::scaled(player.info, player.edge),
            &std::sync::atomic::AtomicBool::new(false),
            |(_, frame)| {
                expected = Some(frame);
                false
            },
        )?;
        Ok((
            player,
            expected.ok_or_else(|| anyhow::anyhow!("无法定位末帧"))?,
        ))
    }
    pub(crate) fn playback_deadline(&self) -> f32 {
        if self.playing {
            self.info.seconds as f32 * 3. + 15.
        } else {
            0.
        }
    }
    pub(crate) fn verify_tail(&self, expected: &ColorImage) -> Result<()> {
        ensure!(
            !self.playing
                && self.at >= self.info.seconds
                && self.loops == 0
                && self.error.is_empty(),
            "视频未正常播放至片尾 · {}",
            self.error
        );
        ensure!(
            self.frame.as_ref().is_some_and(
                |f| f.resolution() == expected.resolution() && f.pixels() == expected.pixels()
            ),
            "显示末帧与独立定位的参考帧不同"
        );
        let [w, h] = self.info.size;
        let [pw, ph] = expected.resolution();
        println!(
            "video_complete=true display={w}x{h} preview={pw}x{ph} tail=match skipped={}",
            self.source.frame_starts.len().saturating_sub(self.frames)
        );
        Ok(())
    }
    pub fn matches(&self, s: &Arc<Original>) -> bool {
        Arc::ptr_eq(&self.source, s)
    }
    pub fn position(&self) -> f64 {
        self.at
    }
    pub fn verify(&self) -> Result<()> {
        // 极短素材的子进程可能在首个采样点前退出，此时不能只凭父进程通过验收。
        #[cfg(all(windows, feature = "metrics"))]
        ensure!(
            !self.info.video || self.info.codec != Codec::Ffmpeg || self.observed_child,
            "未观察到播放中的 FFmpeg 子进程"
        );
        println!("decoder={}", self.backend);
        #[cfg(all(windows, feature = "metrics"))]
        if self.info.video {
            let c = &self.cadence;
            println!(
                "video_first_ms={:.1} max_gap_ms={:.1} gaps_over_1_5_frames={} max_loop_gap_ms={:.1}",
                c.first_ms, c.max_ms, c.slow, c.loop_ms
            );
            println!(
                "max_hold_overrun_ms={:.2} max_buffering_per_gap_ms={:.2}",
                c.max_overrun_ms, c.max_buffering_ms
            );
        }
        if !self.source.frame_starts.is_empty() {
            println!(
                "indexed_frames={} variable={}",
                self.source.frame_starts.len(),
                self.info.variable
            );
        }
        println!(
            "media_frames={} loops={} duration={:.3}s muted={}",
            self.frames, self.loops, self.info.seconds, self.muted
        );
        if self.info.video {
            println!(
                "video_buffering_ms={:.1} max_expired_ms={:.1}",
                self.buffered * 1000.,
                self.late * 1000.
            );
        }
        ensure!(
            self.error.is_empty() && (!self.info.video || self.frames > 1),
            "没有连续解码媒体帧 · {}",
            self.error
        );
        Ok(())
    }
    fn has_audio_tail(&self) -> bool {
        self.info.video
            && self
                .source
                .media
                .is_some_and(|s| self.info.seconds > s.seconds)
    }

    /// 没有逐帧时间表的兼容管道按固定帧率输出。只将视频请求限制到末帧，
    /// 声音和播放器位置仍使用实际时间，防止拖进尾音后 FFmpeg 读到空画面。
    fn video_position(&self) -> f64 {
        if self.at >= self.info.seconds && self.info.video {
            // 滑轨可以停在 duration，解码器仍须从末帧的有效区间读取。
            self.source.frame_starts.last().copied().unwrap_or_else(|| {
                (self.source.media.unwrap().seconds.min(self.info.seconds) - 1. / self.info.fps)
                    .max(0.)
            })
        } else if self.source.frame_starts.is_empty() && self.has_audio_tail() {
            self.at
                .min((self.source.media.unwrap().seconds - 1. / self.info.fps).max(0.))
        } else {
            self.at
        }
    }

    pub fn seek(&mut self, t: f64) {
        self.scrub = None;
        self.decoder = None;
        self.replace_audio();
        let last = if self.has_audio_tail() {
            self.info.seconds
        } else if let Some(&start) = self.source.frame_starts.last() {
            // 最后一帧可能远短于平均帧长，不能按 1/fps 倒推。
            if t >= self.info.seconds {
                start
            } else {
                self.info.seconds
            }
        } else if self.info.video {
            (self.info.seconds - 1. / self.info.fps).max(0.)
        } else {
            self.info.seconds
        };
        self.at = t.clamp(0., last);
        self.origin = self.at;
        self.clock = None;
        self.waiting = true;
        self.error.clear();
    }
    /// 已交付的画面以显示区间的右边界查表。解码暂时跟不上时，播放时钟
    /// 可能已经进入下一帧。拖动和定位期间沿用请求位置，让连续单步可以累加。
    fn frame_index(&self) -> Option<usize> {
        let starts = &self.source.frame_starts;
        if starts.is_empty() {
            return None;
        }
        let count = if !self.waiting
            && self.scrub.is_none()
            && let Some(video) = &self.decoder
        {
            let end = video.displayed_end();
            starts.partition_point(|&time| time < end)
        } else {
            starts.partition_point(|&time| time <= self.at + 1e-9)
        };
        Some(count.saturating_sub(1))
    }

    fn step_frame(&mut self, forward: bool) {
        self.playing = false;
        let starts = &self.source.frame_starts;
        let target = if let Some(i) = self.frame_index() {
            starts[if forward {
                (i + 1).min(starts.len() - 1)
            } else {
                i.saturating_sub(1)
            }]
        } else {
            let delta = if forward { 1. } else { -1. };
            self.at + delta / self.info.fps
        };
        self.seek(target);
    }
    pub fn toggle(&mut self) {
        self.playing = !self.playing;
        self.audio = None;
        self.clock = None;
        if self.playing {
            if self.at >= self.info.seconds
                || (!self.has_audio_tail() && self.decoder.as_ref().is_some_and(|v| v.done))
            {
                self.seek(0.);
            }
            self.origin = self.at;
        } else if self.at < self.info.seconds
            && let Some(i) = self.frame_index()
            && let Some(&end) = self.source.frame_starts.get(i + 1)
            && self.at + 1e-9 >= end
        {
            // 释放解码器后只靠时间重建画面。仅在时钟已经越过可见帧时
            // 回到该帧起点，正常暂停保留帧内进度，自动结束仍停在片尾。
            self.at = self.source.frame_starts[i];
        }
        // 暂停保留当前 Arc，释放预读队列和外部管道。单帧定位还未返回时就
        // 恢复播放，也必须重开连续流，以免把单帧管道的结束误判为片尾。
        self.decoder = None;
    }
    /// 先标记换源，再通过 Drop 通知设备线程。保留输出设备不等于沿用解码器，
    /// 下一轮始终从新的媒体位置与零消费计数开始。
    fn replace_audio(&mut self) {
        #[cfg(windows)]
        if self.playing
            && !self.muted
            && self.scrub.is_none()
            && let Some(sink) = &self.audio
        {
            sink.replacing();
        }
        self.audio = None;
    }

    /// 控件在 update 之后执行。以当前可见位置为新起点，不把新速度套在过去的时间上。
    /// 视频队列仍按源时间排序，可以沿用。音频块和变速队列必须一起替换。
    fn reset_clock(&mut self) {
        self.origin = self.at;
        self.replace_audio();
        self.clock = None;
    }
    fn set_speed(&mut self, speed: Speed) {
        if self.speed != speed {
            self.speed = speed;
            self.reset_clock();
        }
    }
    fn set_muted(&mut self, muted: bool) {
        if self.muted != muted {
            self.muted = muted;
            self.reset_clock();
        }
    }
    /// 任务音视频按百分比调节，普通预览沿用十档。只在进入设备层前统一单位，
    /// 让初次开声卡、播放中调整、定位后重开都使用同一实际增益。
    fn gain_percent(&self) -> u8 {
        if self.job_controls {
            self.volume
        } else {
            self.volume * 10
        }
    }
    fn set_volume(&mut self, volume: u8) {
        self.volume = volume.min(if self.job_controls { 100 } else { 10 });
        // 任务的媒体音量与静音状态独立。普通节点预览调到正值会解除静音。
        if !self.job_controls && self.volume > 0 {
            self.set_muted(false);
        }
        if let Some(audio) = &self.audio {
            audio.set_volume(self.gain_percent());
        }
    }
    fn volume_slider(&mut self, ui: &mut Ui) {
        let mut volume = self.volume;
        let max = if self.job_controls { 100 } else { 10 };
        ui.spacing_mut().slider_width = 104.;
        if ui
            .add(egui::Slider::new(&mut volume, 0..=max).text("音量"))
            .changed()
        {
            self.set_volume(volume);
        }
    }
    /// 设备时钟和墙钟均以输出秒数计量，只在这里换算为媒体时间。
    fn advance_clock(&mut self, now: Instant, audio: Option<(f64, bool)>) {
        if let Some(start) = self.clock {
            let (elapsed, ended) =
                audio.unwrap_or_else(|| (now.duration_since(start).as_secs_f64(), false));
            self.at = self.origin + elapsed * self.speed.factor();
            if ended {
                self.audio = None;
                self.origin = self.at;
                self.clock = Some(now);
            }
        }
    }
    /// 让声卡初始化和视频定位并行。等待解码时可以填充有界队列，但不能消费 PCM。
    /// 仅在播放时钟创建前打开设备，避免较短音轨结束后又从头播放。
    fn prepare_audio(&mut self) {
        if self.playing
            && self.scrub.is_none()
            && self.clock.is_none()
            && self.audio.is_none()
            && !self.muted
            && self.info.has_audio()
        {
            match audio::Sink::new(self) {
                Ok(sink) => {
                    // 前次输出设备断开后可重新尝试，当前请求单独报告打开错误。
                    self.error.clear();
                    self.audio = Some(sink);
                }
                Err(e) => {
                    self.error = format!("无法播放声音 · {e}");
                    self.muted = true;
                }
            }
        }
    }
    fn advance(&mut self, ctx: &Context) -> Result<()> {
        if self.scrub.is_some() {
            self.preview_scrub(ctx);
            return Ok(());
        }
        if !self.playing && !self.waiting {
            return Ok(());
        }
        #[cfg(windows)]
        if let Some(sink) = self.audio.as_ref().filter(|s| s.output_changed()) {
            // 最后一次窗口刷新后仍可能有样本离开旧设备。先结算这部分媒体时间，
            // 再用新采样率重开。已正常耗尽的短音轨继续走墙钟，不能从尾部重播。
            self.advance_clock(Instant::now(), Some(sink.elapsed()));
            if self.audio.is_some() {
                self.reset_clock();
            }
        }
        self.prepare_audio();
        if self.info.video && self.decoder.is_none() {
            #[cfg(all(windows, feature = "metrics"))]
            self.cadence.first_request.get_or_insert_with(Instant::now);
            // 恢复播放时视频可能要从同步点重建参考帧。保留暂停画面，
            // 直到目标帧真正到达再启动播放时钟。提前打开的声卡此时仍只提交静音。
            self.waiting = true;
            self.decoder = Some(decode::Video::for_player(self, ctx)?);
        }
        if let Some(error) = self.audio.as_ref().and_then(audio::Sink::error) {
            // 设备启动失败或被移除。保留当前画面和进度，允许用户重试新默认设备。
            self.error = format!("无法播放声音 · {error}");
            self.set_muted(true);
        }
        self.advance_clock(
            Instant::now(),
            self.audio.as_ref().map(audio::Sink::elapsed),
        );
        if let Some(v) = &mut self.decoder {
            if let Some(frame) = v.poll(self.at)? {
                self.backend = v.backend;
                self.frames += 1;
                #[cfg(all(windows, feature = "metrics"))]
                self.cadence.delivered(
                    Instant::now(),
                    self.loops,
                    v.hold / self.speed.factor(),
                    self.buffered,
                );
                self.frame = Some(Arc::new(frame));
                self.waiting = false;
            }
            // CPU 忙时允许跳过已经解出的过期画面，但不能让播放进度一直超前，
            // 提前循环会让整个片尾永远不可见。无音轨时把时钟限制在已解帧的边界，
            // 一旦队列追上就按原始时间表继续。声卡在播放时仍由设备时钟计时。
            if self.playing
                && !self.waiting
                && !v.done
                && (self.info.codec == Codec::OpenH264
                    || (self.info.codec == Codec::Ffmpeg && !self.source.frame_starts.is_empty()))
            {
                let expired = (-v.until_next(self.at)).max(0.);
                self.late = self.late.max(expired / self.speed.factor());
                // 切轨、变速和解除静音后的首轮必须等到目标帧才放行预读队列。
                // 此时设置墙钟会令新音轨在后续所有帧中一直被跳过。
                if self.clock.is_some()
                    && self.audio.is_none()
                    && expired > 0.
                    && self.at - expired < self.info.seconds - 1e-9
                {
                    self.at -= expired;
                    self.buffered += expired / self.speed.factor();
                    self.origin = self.at;
                    self.clock = Some(Instant::now());
                }
            }
            if self.waiting {
                ensure!(!v.done, "解码未返回目标帧");
                ctx.request_repaint_after(Duration::from_millis(12));
                return Ok(());
            }
        } else {
            self.waiting = false;
        }
        if !self.playing {
            // 暂停后的逐帧定位也只展示一张图，不能留下预读线程和参考帧。
            self.decoder = None;
            return Ok(());
        }
        if self.clock.is_none() {
            self.clock = Some(Instant::now());
            if let Some(sink) = &self.audio {
                // 视频轮询已真正交付目标帧才放行声音。只有音频的文件在同一轮直接放行。
                sink.start();
            }
        }
        if self.at >= self.info.seconds {
            if self.looping {
                self.loops += 1;
                // 静音时可能已启用视频预读，之后打开的声音不能随它跨越循环边界。
                self.audio = None;
                // 保留已在两路限流队列内等候的首帧。开启声音、手动定位和
                // 暂停仍会丢弃旧管道，不能从上一轮继承音频时钟或迟到的图像。
                if self
                    .decoder
                    .as_mut()
                    .is_some_and(decode::Video::restart_loop)
                {
                    self.at = 0.;
                    self.origin = 0.;
                    self.clock = None;
                    self.waiting = true;
                } else {
                    self.seek(0.);
                }
            } else {
                self.at = self.info.seconds;
                self.toggle();
            }
        }
        // 平均帧率不足以决定短尾帧的唤醒时间。队列暂时缺帧时也只短暂等待。
        let mut wait = 0.8 / self.info.fps.clamp(25., 60.);
        if let Some(d) = &self.decoder {
            wait = wait.min(d.until_next(self.at).max(0.002));
        }
        ctx.request_repaint_after(Duration::from_secs_f64(
            (wait / self.speed.factor()).max(0.002),
        ));
        Ok(())
    }
    pub fn update(&mut self, ctx: &Context) {
        if let Err(e) = self.advance(ctx) {
            self.playing = false;
            self.waiting = false;
            self.audio = None;
            self.decoder = None;
            self.clock = None;
            self.error = format!("{e:#}");
        }
    }
    pub fn controls(&mut self, ui: &mut Ui) {
        // 左右方向键由图库切换作品，逗号和句号在当前作品内逐帧定位。
        if !ui.ctx().egui_wants_keyboard_input() {
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Space)) {
                self.toggle();
            }
            if self.info.video {
                for (key, forward) in [(Key::Comma, false), (Key::Period, true)] {
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
                        self.step_frame(forward);
                    }
                }
            }
        }
        ui.horizontal_centered(|ui| {
            let jumps = self.job_controls && !self.info.video && ui.available_width() >= 520.;
            if jumps && ui.button("回到开头").clicked() {
                // 对应 WaveAudioPlayer 的 seekToStart，保留原有播放状态。
                self.seek(0.);
            }
            if ui
                .button(if self.playing { "暂停" } else { "播放" })
                .clicked()
            {
                self.toggle();
            }
            if jumps && ui.button("跳到结尾").clicked() {
                // 原版 seekToEnd 会暂停。先停止播放，避免开着循环时立即回到开头。
                self.playing = false;
                self.seek(self.info.seconds);
            }
            if self.info.video && ui.available_width() >= 520. {
                for (label, forward) in [("上一帧", false), ("下一帧", true)] {
                    if ui
                        .button(label)
                        .on_hover_text(if forward {
                            "下一帧  ."
                        } else {
                            "上一帧  ,"
                        })
                        .clicked()
                    {
                        self.step_frame(forward);
                    }
                }
            }
            let compact = ui.available_width() < 415.;
            if !compact {
                ui.monospace(time(self.position()));
            }
            let starts = &self.source.frame_starts;
            if ui.available_width() >= 575.
                && let Some(index) = self.frame_index()
            {
                let frame = index + 1;
                ui.monospace(format!(
                    "{frame:0width$}/{}",
                    starts.len(),
                    width = starts.len().ilog10() as usize + 1
                ))
                .on_hover_text("当前画面帧号（定位时为目标帧） / 总帧数");
            }
            let mut value = self.at;
            // 多轨视频让当前轨号直接可见。窄面板保留同一入口，收起轨号给进度条让位。
            let show_track = !compact && self.info.video && self.info.tracks.count > 1;
            // 展开音频控件直接露出音量，窄窗复用倍速菜单，避免挤掉进度条。
            let inline_volume =
                self.job_controls && !self.info.video && ui.available_width() >= 650.;
            let reserve = if compact { 128. } else { 230. }
                + if inline_volume { 210. } else { 0. }
                + if self.info.has_audio() { 80. } else { 0. }
                + if show_track { 64. } else { 0. };
            ui.spacing_mut().slider_width = (ui.available_width() - reserve).max(36.);
            let bar = ui.add(
                egui::Slider::new(&mut value, 0.0..=self.info.seconds)
                    .show_value(false)
                    .smart_aim(false),
            );
            // 拖动时只显示预览，失去捕获也要按最终位置提交一次，避免永久静音。
            if bar.dragged() {
                self.scrub_to(value, ui.ctx());
            } else if bar.drag_stopped() || self.scrub.is_some() {
                self.finish_scrub(value);
                // 本帧已绘制过媒体区域。命中暂停缓存后没有解码线程再唤醒窗口。
                ui.ctx().request_repaint();
            } else if bar.changed() {
                self.seek(value);
            }
            if !compact {
                ui.monospace(time(self.info.seconds));
            }
            ui.toggle_value(&mut self.looping, "循环");
            if self.info.has_audio()
                && ui
                    .button(if self.muted { "开启声音" } else { "静音" })
                    .clicked()
            {
                self.set_muted(!self.muted);
            }
            if inline_volume {
                self.volume_slider(ui);
            }
            let label = if show_track {
                egui::WidgetText::from(format!("{} · 音轨 {}", self.speed.label(), self.track + 1))
            } else {
                egui::WidgetText::from(self.speed.label())
            };
            ui.menu_button(label, |ui| {
                ui.label("播放速度");
                ui.horizontal(|ui| {
                    for speed in [Speed::Half, Speed::Normal, Speed::Double] {
                        if ui
                            .selectable_label(self.speed == speed, speed.label())
                            .clicked()
                        {
                            self.set_speed(speed);
                            ui.close();
                        }
                    }
                });
                if self.info.has_audio() {
                    self.track_choices(ui);
                    if !inline_volume {
                        ui.separator();
                        self.volume_slider(ui);
                    }
                }
            })
            .response
            .on_hover_text(if self.info.video && self.info.tracks.count > 1 {
                "播放速度、音量与音轨切换"
            } else if self.info.has_audio() && !inline_volume {
                "播放速度与音量"
            } else {
                "播放速度"
            });
        });
        // 控件在本帧的 update 之后运行。已明确恢复播放或开启声音时立即准备，
        // 让设备初始化与本帧的 CPU 绘制重叠。拖动中、暂停和静音时都不开设备。
        // PCM 的消费仍须等 advance 确认目标画面已经交付。
        self.prepare_audio();
    }
}
