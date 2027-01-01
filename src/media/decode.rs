//! FFmpeg 只作为软件编解码器，向 Rust 输出 RGB 或 PCM。禁止硬件设备、
//! 网络协议和播放列表，不启动播放器窗口，所有用户路径作为单独参数传递。
use super::*;
use anyhow::Context;
use serde_json::Value as V;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    io::{self, Read},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
};
const FORMATS: &str =
    "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,gif,apng,ogg,wav,mp3,flac,aac,asf,mpegts";
fn tool(name: &str) -> Command {
    let mut cmd = Command::new(match std::env::var_os("BETTER_CUI_FFMPEG_DIR") {
        Some(dir) => Path::new(&dir).join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
        None => name.into(),
    });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd.args([
        "-v",
        "error",
        "-protocol_whitelist",
        "file,pipe",
        "-format_whitelist",
        FORMATS,
        "-threads",
        "2",
        "-max_pixels",
        "33554432",
    ]);
    cmd
}

pub(crate) mod mux;
mod packets;
mod startup;
pub(super) use startup::Startup;

impl Startup {
    pub fn probe(self, path: &Path) -> Result<(Info, Vec<f64>)> {
        let mut cmd = tool("ffprobe");
        const STREAMS: &str = concat!(
            "stream=index,codec_type,codec_name,width,height,avg_frame_rate,r_frame_rate,start_time,duration:",
            "stream_side_data=rotation:stream_disposition=attached_pic,default:format=duration,start_time"
        );
        // 对短片在同一次探测中读取有上限的包时间戳，不额外运行第二个探测进程。
        // 达到包数上限时不能把截断的前段当成整条时间线。
        let indexed = matches!(
            path.to_str().and_then(super::extension),
            Some("webm" | "mkv")
        );
        if indexed {
            cmd.args(["-read_intervals", &format!("%+#{}", packets::LIMIT)]);
            cmd.args([
                "-show_entries",
                &format!("{STREAMS}:packet=stream_index,pts_time:packet_side_data="),
            ]);
        } else {
            cmd.args(["-show_entries", STREAMS]);
        }
        cmd.args(["-of", "json=compact=1", "-i"]).arg(path);
        // 仅查询指定字段，不需要把容器内嵌的工作流或封面读进 JSON。
        let out = self
            .capture(cmd, "ffprobe", 4 << 20)
            .context("无法读取媒体信息，请检查 ffprobe、BETTER_CUI_FFMPEG_DIR 或 PATH")?;
        let data: V = serde_json::from_slice(&out)?;
        let streams = crate::graph::list(&data["streams"]);
        let video = streams
            .iter()
            .find(|v| v["codec_type"] == "video" && v["disposition"]["attached_pic"] != 1);
        let tracks = Tracks::external(streams, video.is_some());
        ensure!(video.is_some() || tracks.count > 0, "没有可播放的音视频流");
        let seconds = std::iter::once(&data["format"])
            .chain(streams)
            .filter_map(|s| s["duration"].as_str()?.parse::<f64>().ok())
            .find(|d| d.is_finite() && *d > 0. && *d <= 86400.)
            .context("媒体时长无效或超过 24 小时")?;
        let mut info = Info {
            seconds,
            tracks,
            video: video.is_some(),
            fps: 0.,
            codec: Codec::Ffmpeg,
            variable: false,
            size: [1024, 320],
        };
        if let Some(v) = video {
            let w = v["width"].as_u64().unwrap_or(0);
            let h = v["height"].as_u64().unwrap_or(0);
            ensure!(
                w > 0 && h > 0 && w <= 16384 && h <= 16384 && w * h <= 33554432,
                "视频分辨率过大或无效"
            );
            info.size = [w as usize, h as usize];
            // ffmpeg 默认应用容器中的旋转标记，竖屏手机视频应按旋转后的大小显示。
            if crate::graph::list(&v["side_data_list"])
                .iter()
                .any(|s| s["rotation"].as_i64().unwrap_or(0).rem_euclid(180) == 90)
            {
                info.size.swap(0, 1);
            }
            info.fps = ["avg_frame_rate", "r_frame_rate"]
                .iter()
                .filter_map(|k| {
                    let (a, b) = v[*k].as_str()?.split_once('/')?;
                    Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?)
                })
                .find(|n| n.is_finite() && *n > 0.)
                .unwrap_or(24.)
                .clamp(1., 60.);
        }
        let starts = if indexed
            && let Some(v) = video
            && let Some(times) = packets::presentation(&data, v, seconds)
        {
            info.fps = times.len() as f64 / seconds;
            info.variable = packets::variable(&times, seconds);
            times
        } else {
            Vec::new()
        };
        // 只有轨道起点与容器一致且有独立时长时，才可把画面和尾音分开。
        // 无时间表时，拖入音频尾部仍需从真实的最后一张图开始解码。
        let number = |field: &V| field.as_str()?.parse::<f64>().ok();
        if starts.is_empty()
            && info.has_audio()
            && let Some(v) = video
            && number(&v["start_time"]) == Some(0.)
            && number(&data["format"]["start_time"]) == Some(0.)
            && let Some(end) = number(&v["duration"])
            && end > 0.
            && end < seconds
        {
            info.tracks.end = seconds;
            info.seconds = end;
        }
        Ok((info, starts))
    }
}
fn input(path: &Path, seconds: f64) -> Command {
    let mut cmd = tool("ffmpeg");
    cmd.args(["-nostdin", "-filter_threads", "2", "-hwaccel", "none"]);
    if seconds > 0. {
        cmd.args(["-ss", &format!("{seconds:.9}")]);
    }
    cmd.arg("-i").arg(path);
    cmd
}
fn video(
    path: &Path,
    info: Info,
    edge: usize,
    seconds: f64,
    indexed: bool,
) -> (Command, [usize; 2]) {
    let mut cmd = input(path, seconds);
    let factor = (edge as f64 / info.size[0].max(info.size[1]) as f64).min(1.);
    let size = info
        .size
        .map(|x| ((x as f64 * factor).round() as usize).max(1));
    // 有显示时间表时，管道需要逐张交付源画面。fps 滤镜和输出端的恒帧率
    // 同步都会增删帧，导致后续 RGB 像素与时间表永久错位。
    let scale = format!("scale={}:{}:flags=bilinear", size[0], size[1]);
    let filter = if indexed {
        cmd.args(["-fps_mode", "passthrough"]);
        scale
    } else {
        format!("fps={:.8}:round=near:eof_action=pass,{scale}", info.fps)
    };
    cmd.args([
        "-map", "0:V:0", "-an", "-sn", "-dn", "-vf", &filter, "-threads", "1", "-pix_fmt", "rgb24",
        "-f", "rawvideo",
    ]);
    (cmd, size)
}
fn pcm(path: &Path, seconds: f64, rate: u32, channels: u16, track: usize) -> Command {
    let mut cmd = input(path, seconds);
    cmd.args([
        "-map",
        &format!("0:a:{track}"),
        // 裸 PCM 不携带时间戳。按输入定位后的相对时间补齐晚起音轨，
        // 不让视频开始或向前定位时第一包声音抢先播放。
        "-af",
        &format!("aresample={rate}:first_pts=0"),
        "-vn",
        "-sn",
        "-dn",
        "-ac",
        &channels.to_string(),
        "-ar",
        &rate.to_string(),
        "-f",
        "f32le",
        "pipe:1",
    ]);
    cmd
}
impl Startup {
    pub fn poster(self, path: &Path, info: Info, indexed: bool) -> Result<ColorImage> {
        if !info.video {
            return self.consume(
                pcm(path, 0., WAVE_RATE, 1, info.tracks.default),
                "waveform",
                move |pipe| waveform(pipe, info),
            );
        }
        let (mut cmd, size) = video(path, info, 640, 0., indexed);
        cmd.args(["-frames:v", "1", "pipe:1"]);
        let expected = size[0] * size[1] * 3;
        let out = self
            .capture(cmd, "poster", expected)
            .context("视频首帧解码失败")?;
        ensure!(out.len() == expected, "视频首帧长度不足");
        Ok(ColorImage::from_rgb(size, &out))
    }
}
const WAVE_RATE: u32 = 8000;

/// 管道不保证每次交付完整的 f32。余下的 1–3 个字节必须带到下次读取；
/// 文件结束仍不完整时拒绝展示残缺的波形，避免让截断的输出看似成功。
fn waveform(mut pipe: impl Read, info: Info) -> Result<ColorImage> {
    let [w, _] = info.size;
    let mut peaks = vec![0f32; w];
    let mut block = [0u8; 16384];
    let mut offset = 0;
    let mut count = 0usize;
    loop {
        let n = match pipe.read(&mut block[offset..]) {
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        if n == 0 {
            break;
        }
        let len = n + offset;
        for sample in block[..len].chunks_exact(4) {
            let col = (count as f64 * w as f64 / (info.seconds * WAVE_RATE as f64)) as usize;
            let peak = &mut peaks[col.min(w - 1)];
            *peak = peak.max(f32::from_le_bytes(sample.try_into().unwrap()).abs());
            count += 1;
        }
        offset = len % 4;
        block.copy_within(len - offset..len, 0);
    }
    ensure!(count > 0 && offset == 0, "音频为空或末尾样本不完整");
    Ok(draw_waveform(info, peaks))
}
pub(super) fn draw_waveform(info: Info, peaks: Vec<f32>) -> ColorImage {
    let [w, h] = info.size;
    let mut img = ColorImage::filled(info.size, C::from_rgb(23, 28, 38));
    let max = peaks.iter().copied().fold(0.1_f32, f32::max);
    for (x, v) in peaks.into_iter().enumerate() {
        let r = ((v / max * h as f32 * 0.41) as usize).min(h / 2 - 1);
        for y in h / 2 - r..=h / 2 + r {
            img.pixels_mut()[y * w + x] = C::from_rgb(99, 196, 212);
        }
    }
    img
}

/// 子进程与播放窗口同寿命。跳转后旧管道的帧不会进入新的接收端。
/// 析构时先终止并回收子进程，之后才允许最后一个临时文件引用被释放。
pub struct Pipe {
    child: Child,
    #[cfg(all(windows, feature = "metrics"))]
    meter: crate::metrics::DecoderState,
}
impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Pipe {
    /// 先接管进程，再提取标准输出。管道出错、首帧过大或诊断提前退出时，
    /// 都由同一个 Drop 回收子进程，防止临时媒体文件被长时间占用。
    fn spawn(mut cmd: Command) -> Result<Self> {
        Ok(Self {
            child: cmd.spawn().context("无法启动 FFmpeg 工具")?,
            #[cfg(all(windows, feature = "metrics"))]
            meter: Default::default(),
        })
    }

    fn open(
        cmd: Command,
        block: usize,
        depth: usize,
        pcm: bool,
    ) -> Result<(Self, Receiver<Vec<u8>>)> {
        let mut process = Self::spawn(cmd)?;
        let mut pipe = process.child.stdout.take().context("解码管道不可用")?;
        let (tx, rx) = mpsc::sync_channel(depth);
        std::thread::spawn(move || {
            loop {
                let mut bytes = vec![0u8; block];
                let mut filled = 0;
                while filled < block {
                    match pipe.read(&mut bytes[filled..]) {
                        Ok(0) => {
                            if pcm && filled > 0 {
                                bytes.truncate(filled);
                                let _ = tx.send(bytes);
                            }
                            return;
                        }
                        Ok(n) => filled += n,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => return,
                    }
                }
                if tx.send(bytes).is_err() {
                    return;
                }
            }
        });
        Ok((process, rx))
    }
    /// 用真实解码器句柄核对播放与跳转。只供显式计量测试使用，普通播放不查询 WDDM。
    #[cfg(all(test, windows, feature = "metrics"))]
    pub(super) fn sample_audio(
        &mut self,
        meter: &mut crate::metrics::Meter,
        waiting: bool,
    ) -> Result<bool> {
        if let Some(status) = self.child.try_wait()? {
            ensure!(status.success(), "音频播放解码器退出失败");
            return Ok(false);
        }
        meter.sample_decoder((&mut self.child, &mut self.meter), waiting)?;
        Ok(true)
    }

    pub fn audio(
        path: &Path,
        seconds: f64,
        rate: u32,
        channels: u16,
        track: usize,
    ) -> Result<(Self, Receiver<Vec<u8>>)> {
        Self::open(
            pcm(path, seconds, rate, channels, track),
            1024 * 4 * channels as usize,
            8,
            true,
        )
    }
}

/// 原生视频和动图随帧交付截止时间。外部管道只传 RGB，由 Rust 配对显示时间。
enum Frames {
    Rgb(Receiver<Vec<u8>>, packets::Schedule),
    // 进程内帧在解码线程完成格式转换，4K 缩小路径直接交付最终像素。
    Timed(Receiver<(f64, ColorImage, &'static str)>),
}
pub struct Video {
    /// 只在真正交付画面时更换名称，避免把预读或失败的尝试计为实际解码。
    pub(super) backend: &'static str,
    pipe: Option<Pipe>,
    cancel: Arc<AtomicBool>,
    error: Option<Receiver<String>>,
    rx: Frames,
    size: [usize; 2],
    next: f64,
    // 记录实际交付的最后一帧应停留多久。跳帧后不能把跳过的时长也算进来。
    #[cfg(all(windows, feature = "metrics"))]
    pub hold: f64,
    pub done: bool,
    // 只在可跨循环预读的管道上存在。到达此边界后，接收端必须等待播放器
    // 显式回绕；否则一次过晚的 poll 会把下一轮的所有帧都判为过期。
    loop_end: Option<f64>,
}
impl Drop for Video {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.pipe.take();
    }
}
struct Delivery {
    playing: bool,
    looping: bool,
    first: Option<egui::Context>,
}
impl Video {
    /// 仅在本轮 poll 已返回过画面后使用。即便队列已经关闭，这个值仍是
    /// 最后交给界面的画面的右开时间边界，不受播放时钟或预读进度影响。
    pub(super) fn displayed_end(&self) -> f64 {
        self.next
    }

    pub fn until_next(&self, at: f64) -> f64 {
        if self.done {
            f64::INFINITY
        } else {
            self.next - at
        }
    }
    #[cfg(all(windows, feature = "metrics"))]
    pub fn child(&mut self) -> Result<Option<crate::metrics::Decoder<'_>>> {
        let Some(pipe) = &mut self.pipe else {
            return Ok(None);
        };
        let child = &mut pipe.child;
        Ok(child
            .try_wait()?
            .is_none()
            .then_some((child, &mut pipe.meter)))
    }

    pub fn restart_loop(&mut self) -> bool {
        if self.at_loop_end() && !self.done {
            self.next = 0.;
            return true;
        }
        false
    }

    fn at_loop_end(&self) -> bool {
        self.loop_end.is_some_and(|end| self.next >= end)
    }

    pub(super) fn for_player(p: &Player, ctx: &egui::Context) -> Result<Self> {
        Self::launch(
            &p.source.path,
            p.info,
            &p.source.frame_starts,
            p.video_position(),
            p.edge,
            Delivery {
                // 拖动只允许单帧请求，原先的播放状态在松手后继续使用。
                playing: p.playing && p.scrub.is_none(),
                looping: p.looping && p.scrub.is_none() && (p.muted || !p.info.has_audio()),
                first: Some(ctx.clone()),
            },
        )
    }

    #[cfg(test)]
    pub fn open(
        path: &Path,
        info: Info,
        starts: &[f64],
        seconds: f64,
        edge: usize,
        playing: bool,
        looping: bool,
    ) -> Result<Self> {
        Self::launch(
            path,
            info,
            starts,
            seconds,
            edge,
            Delivery {
                playing,
                looping,
                first: None,
            },
        )
    }

    fn launch(
        path: &Path,
        info: Info,
        starts: &[f64],
        seconds: f64,
        edge: usize,
        Delivery {
            playing,
            looping,
            mut first,
        }: Delivery,
    ) -> Result<Self> {
        let cancel = Arc::new(AtomicBool::new(false));
        if matches!(info.codec, Codec::Animation | Codec::OpenH264) {
            // 预读循环把 next == loop_end 视为已交付末帧。拖到尾音末端时
            // 首次轮询仍须取一帧，两个解码器也必须从同一个有效的显示时间开始。
            // GIF/WebP 的最后一帧同样是右开区间。指针按在进度条最右端时
            // 仍需交付这帧，不能在 duration 处得到空迭代器。
            let seconds = starts.last().map_or(seconds, |last| seconds.min(*last));
            let size = avc::scaled(info, edge);
            let webp = path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("webp"));
            let path = path.to_owned();
            // 大图连续播放时，在第二个独立句柄上预读下一同步段。try_clone
            // 共享文件位置，两个读取器会互相干扰。暂停定位和悬停预览不预读。
            let prefetch = playing
                && edge >= 1920
                && info.large_avc()
                && info.fps >= 24.
                && std::thread::available_parallelism().is_ok_and(|n| n.get() >= 4);
            let repeat = looping && prefetch;
            let (tx, rx) = mpsc::sync_channel(2);
            let (err, error) = mpsc::channel();
            let worker = cancel.clone();
            let alpha = info.codec == Codec::Animation;
            let last_frame = starts.last().copied();
            std::thread::spawn(move || {
                // 文件打开也可能遇到慢盘。只在工作线程取句柄，避免阻塞事件循环。
                let result = (|| -> Result<()> {
                    if worker.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    let file = std::fs::File::open(&path)?;
                    let prefetch = prefetch.then(|| std::fs::File::open(&path).ok()).flatten();
                    // 暂停定位只需要目标帧。即使 UI 还没轮询，也立即结束解码，
                    // 释放文件、参考帧和像素转换缓冲，避免填满队列再等接收端销毁。
                    if worker.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    let mut send = |packet| {
                        if tx.send(packet).is_err() {
                            return false;
                        }
                        // 首帧可用时主动唤醒。后续仍按时间表显示，预读帧不能造成持续重绘。
                        if let Some(ctx) = first.take() {
                            ctx.request_repaint()
                        }
                        playing
                    };
                    if alpha {
                        animation::stream(file, webp, seconds, size, &worker, |(end, raw)| {
                            send((
                                end,
                                ColorImage::from_rgba_unmultiplied(size, &raw),
                                "in_process_animation",
                            ))
                        })
                    } else {
                        // 声音比画面长时，尾帧保持到播放器时间线结束。两种 CPU
                        // 解码器和跨循环预读共用这个边界，不消耗下一轮的首帧。
                        avc::play(
                            file,
                            prefetch,
                            repeat,
                            seconds,
                            size,
                            &worker,
                            |(end, frame, backend)| {
                                let until = if last_frame.is_some_and(|last| end > last) {
                                    end.max(info.seconds)
                                } else {
                                    end
                                };
                                send((until, frame, backend))
                            },
                        )
                    }
                })();
                if let Err(e) = result {
                    let _ = err.send(format!("{e:#}"));
                    if let Some(ctx) = first.take() {
                        ctx.request_repaint()
                    }
                }
            });
            return Ok(Self {
                pipe: None,
                cancel,
                error: Some(error),
                backend: "pending",
                rx: Frames::Timed(rx),
                size,
                next: seconds,
                #[cfg(all(windows, feature = "metrics"))]
                hold: 0.,
                loop_end: repeat.then_some(info.seconds),
                done: false,
            });
        }
        let (seek, schedule) = packets::Schedule::new(starts, info, seconds, playing);
        let (mut cmd, size) = video(path, info, edge, seek, !starts.is_empty());
        if !playing {
            cmd.args(["-frames:v", "1"]);
        }
        cmd.arg("pipe:1");
        let (pipe, rx) = Pipe::open(cmd, size[0] * size[1] * 3, 2, false)?;
        Ok(Self {
            pipe: Some(pipe),
            cancel,
            error: None,
            backend: "ffmpeg_cpu",
            rx: Frames::Rgb(rx, schedule),
            size,
            next: seconds,
            #[cfg(all(windows, feature = "metrics"))]
            hold: 0.,
            loop_end: None,
            done: false,
        })
    }
    /// 界面接收队列最多暂存两帧，高分辨率视频的分段预读另有独立上限。跳过已过期的帧，外部 RGB 管道只转换最后一帧。
    pub fn poll(&mut self, at: f64) -> Result<Option<ColorImage>> {
        if let Some(error) = &self.error
            && let Ok(e) = error.try_recv()
        {
            anyhow::bail!("{e}");
        }
        let mut latest = None;
        let mut raw = None;
        while self.next <= at + 1e-9 && !self.done && !self.at_loop_end() {
            let next = match &mut self.rx {
                Frames::Rgb(rx, schedule) => match rx.try_recv() {
                    Ok(bytes) => {
                        raw = Some(bytes);
                        Ok(schedule.next_end(self.next)?)
                    }
                    Err(mpsc::TryRecvError::Disconnected) if !schedule.complete() => {
                        anyhow::bail!("解码器提前退出，视频帧数少于时间表");
                    }
                    Err(e) => Err(e),
                },
                Frames::Timed(rx) => rx.try_recv().map(|(end, frame, backend)| {
                    self.backend = backend;
                    latest = Some(frame);
                    end
                }),
            };
            match next {
                Ok(end) => {
                    #[cfg(all(windows, feature = "metrics"))]
                    {
                        self.hold = end - self.next;
                    }
                    self.next = end;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => self.done = true,
            }
        }
        Ok(latest.or_else(|| raw.map(|v| ColorImage::from_rgb(self.size, &v))))
    }
}

#[cfg(test)]
#[test]
fn waveform_short_reads_and_incomplete_tail() -> Result<()> {
    let info = Info {
        video: false,
        tracks: Tracks::SINGLE,
        size: [4, 16],
        seconds: 4. / WAVE_RATE as f64,
        fps: 0.,
        variable: false,
        codec: Codec::Ffmpeg,
    };
    let samples = [0.125f32, -1., 0.5, -0.25];
    let expected = draw_waveform(info, vec![0.125, 1., 0.5, 0.25]);
    let bytes = samples
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    for i in 1..bytes.len() {
        let actual = waveform(bytes[..i].chain(&bytes[i..]), info)?;
        assert_eq!(actual.pixels(), expected.pixels());
    }
    for n in [0, 13, 14, 15] {
        assert!(waveform(&bytes[..n], info).is_err());
    }
    Ok(())
}

/// 固定空队列，模拟画面落后于声音且用户刚换轨。使用静音模式观察同一路
/// 初始化分支，避免测试设备产生声音。旧逻辑会把新轨起点错误地回退至 0.4 秒。
#[cfg(test)]
#[test]
fn tail_seek_and_clock_reset_during_video_stall() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/timing.mp4");
    let (_, source) = super::local(&path)?;
    let mut p = super::Player::new(Arc::new(source), 640);
    p.info.seconds += 1.;
    let mut decoder = Video::open(
        &path,
        p.info,
        &p.source.frame_starts,
        p.info.seconds,
        640,
        false,
        false,
    )?;
    // 强制应用预读循环的结束判定，测试机不必具备 4K、多核或 MF。
    decoder.loop_end = Some(p.info.seconds);
    assert!(!decoder.at_loop_end());
    assert_eq!(decoder.next, *p.source.frame_starts.last().unwrap());
    let (_producer, empty) = mpsc::sync_channel(1);
    decoder.rx = Frames::Timed(empty);
    decoder.error = None;
    decoder.next = 0.4;
    p.decoder = Some(decoder);
    p.waiting = false;
    p.at = 0.5;
    p.reset_clock();
    p.advance(&egui::Context::default())?;
    assert_eq!((p.at, p.origin, p.buffered), (0.5, 0.5, 0.));
    assert!(p.clock.is_some());
    Ok(())
}
