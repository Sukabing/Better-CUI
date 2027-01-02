//! 仅在用户启用声音时打开系统默认输出设备。音频线程只从有界队列
//! 取样，缺数据时送静音，不做文件或进程操作，也不改变系统音量。
use super::{
    Codec, Info, Player, Speed,
    decode::{Pipe, draw_waveform},
};
use anyhow::{Context, Result, bail};
use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use rodio::{
    Decoder, Source,
    conversions::{ChannelCountConverter, SampleRateConverter},
};
use std::{fs::File, time::Duration};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
};

/// 生产播放器和不打开声卡的回归测试共用同一条选轨路径。持有外部管道
/// 直到声音接收端释放，切换时不能把旧管道的数据送进新轨。
type Decoded = (Option<Pipe>, Receiver<Vec<u8>>);

#[cfg(test)]
pub(super) fn decode_track(player: &Player, rate: u32, channels: u16) -> Result<Decoded> {
    decode(
        &player.source.path,
        player.info.codec,
        player.origin,
        player.track,
        rate,
        channels,
    )
}

fn decode(
    path: &Path,
    codec: Codec,
    start: f64,
    track: usize,
    rate: u32,
    channels: u16,
) -> Result<Decoded> {
    // 外部探测的容器可能交织多个音频流和视频包。通用音频文件读取器没有
    // 容器级轨道选择与时间偏移，不能把 0 号音轨当成独立的音频文件打开。
    if codec == Codec::Ffmpeg {
        anyhow::ensure!(!super::internal_only(), "此媒体的声音需要兼容解码器");
    } else {
        match track_samples(path, start, rate, channels, track) {
            Ok(rx) => return Ok((None, rx)),
            Err(e) if super::internal_only() => return Err(e),
            Err(_) => {}
        }
    }
    let (pipe, rx) = Pipe::audio(path, start, rate, channels, track)?;
    Ok((Some(pipe), rx))
}

/// 每个播放器首次启用声音时才创建一个设备线程。切轨、拖动和变速共用它，
/// 即使系统枚举或关闭设备很慢，也不能阻塞画布或同时打开几十个流。
pub(super) struct Worker(Sender<Request>);

struct Request {
    source: Arc<super::Original>,
    codec: Codec,
    start: f64,
    track: usize,
    speed: Speed,
    state: Arc<State>,
    // 仅界面持有发送端。拖动开始时发送保留设备的绝对截止时刻，
    // 释放 Sink 时自动断开，唤醒当前设备线程。
    release: Receiver<std::time::Instant>,
}

#[derive(Default)]
struct State {
    clock: AtomicU64,
    rate: AtomicU32,
    // 设备端统一为百分比，避免历史结果和节点预览使用不同的满幅值。
    volume: AtomicU8,
    // 独立于 rate，设备可已就绪但视频仍在从关键帧解码。每次定位使用全新状态。
    started: AtomicBool,
    cancelled: AtomicBool,
    stopped: AtomicBool,
    failed: AtomicBool,
    // WASAPI 报错时默认端点可能已经切换。等设备线程核对后再决定重开或提示中断。
    #[cfg(windows)]
    driver_error: AtomicBool,
    // 仅连续切换允许短暂保留现有输出。暂停、静音和销毁仍立即通知设备退出。
    #[cfg(windows)]
    replace: AtomicBool,
    #[cfg(windows)]
    reroute: AtomicBool,
    startup_error: std::sync::OnceLock<String>,
    #[cfg(all(test, windows, feature = "metrics"))]
    audit: Option<Arc<device_clock::Audit>>,
}

#[cfg(windows)]
const SCRUB_HOLD: Duration = Duration::from_secs(2);

pub struct Sink {
    state: Arc<State>,
    _release: Sender<std::time::Instant>,
}

impl Drop for Sink {
    fn drop(&mut self) {
        // 回调可能已拿到旧块。无需等待驱动退出，提交前会再次检查本次请求的状态。
        self.state.cancelled.store(true, Ordering::Release);
    }
}

#[cfg(windows)]
mod handoff;

struct Output {
    _stream: cpal::Stream,
    _pipe: Option<Pipe>,
    // 字段按声明顺序释放，保证外部解码器退出后才允许删除临时原片。
    _source: Arc<super::Original>,
    #[cfg(windows)]
    device: cpal::Device,
    #[cfg(windows)]
    config: cpal::StreamConfig,
    #[cfg(windows)]
    format: SampleFormat,
    #[cfg(windows)]
    slot: handoff::Handoff,
    // 驱动错误回调绑定物理流的初始状态。后续换源只替换媒体时钟。
    #[cfg(windows)]
    driver: Arc<State>,
}

impl Worker {
    fn spawn() -> Result<Self> {
        let (tx, rx) = mpsc::channel::<Request>();
        std::thread::Builder::new()
            .name("preview-audio".into())
            .spawn(move || {
                let mut pending = None;
                while let Some(request) = pending.take().or_else(|| rx.recv().ok()) {
                    let state = request.state.clone();
                    if state.cancelled.load(Ordering::Acquire) {
                        continue;
                    }
                    #[cfg(all(test, windows, feature = "metrics"))]
                    let _guard = state.audit.as_ref().map(|audit| audit.opening());
                    // CPAL 流不保证可跨线程转移。创建、等待关闭以及析构在同一个线程完成。
                    // request 持有原文件，直至流和可能存在的 FFmpeg 管道都已回收。
                    match request.open() {
                        Ok(Some(output)) => {
                            #[cfg(windows)]
                            {
                                pending = output.follow(request, &rx);
                            }
                            #[cfg(not(windows))]
                            {
                                let _ = request.release.recv();
                                drop(output);
                            }
                        }
                        Ok(None) => {}
                        Err(e) => {
                            let _ = state.startup_error.set(format!("{e:#}"));
                        }
                    }
                }
            })
            .context("声音设备线程启动失败")?;
        Ok(Self(tx))
    }
}

/// CPAL 的 WASAPI Device 相等性比较 IMMDevice::GetId。耳机和音箱可以
/// 重名，重复枚举同一端点又会产生不同的 COM 指针。
#[cfg(windows)]
fn same_endpoint(left: &cpal::Device, right: &cpal::Device) -> bool {
    use cpal::platform::DeviceInner::Wasapi;
    match (left.as_inner(), right.as_inner()) {
        (Wasapi(old), Wasapi(new)) => old == new,
    }
}

#[cfg(windows)]
enum OutputEnd {
    Released,
    Changed,
    Expired,
}

impl Request {
    fn output(&self) -> Option<cpal::Device> {
        let host = cpal::default_host();
        let default = host.default_output_device()?;
        // 双设备专项仅替换当前播放器看到的默认值，不写系统设置，仍用真实声卡。
        #[cfg(all(windows, test, feature = "metrics"))]
        if self.state.audit.as_ref().is_some_and(|a| a.alternate()) {
            return host
                .output_devices()
                .ok()?
                .find(|d| !same_endpoint(&default, d));
        }
        Some(default)
    }

    /// 打开默认设备前后都允许取消。过期请求不启动解码，尤其不能在切换后突然出声。
    fn open(&self) -> Result<Option<Output>> {
        #[cfg(all(test, windows, feature = "metrics"))]
        if let Some(audit) = &self.state.audit {
            audit.mark(1);
        }
        let device = self.output().context("未找到音频设备")?;
        #[cfg(all(test, windows, feature = "metrics"))]
        if let Some(audit) = &self.state.audit {
            audit.mark(2);
        }
        let config = device.default_output_config()?;
        #[cfg(all(test, windows, feature = "metrics"))]
        if let Some(audit) = &self.state.audit {
            audit.mark(3);
        }
        let rate = config.sample_rate().0;
        anyhow::ensure!(rate > 0 && config.channels() > 0, "无效的音频输出格式");
        let state = &self.state;
        if state.cancelled.load(Ordering::Acquire) {
            return Ok(None);
        }
        let (pipe, rx) = decode(
            &self.source.path,
            self.codec,
            self.start,
            self.track,
            rate,
            config.channels(),
        )?;
        #[cfg(all(test, windows, feature = "metrics"))]
        if state.audit.is_some() {
            anyhow::ensure!(pipe.is_none(), "设备测试不能退回外部管道");
        }
        if state.cancelled.load(Ordering::Acquire) {
            return Ok(None);
        }
        #[cfg(all(test, windows, feature = "metrics"))]
        if let Some(audit) = &self.state.audit {
            audit.mark(4);
        }
        let rx = self.speed.stream(rx, rate, config.channels());
        state.rate.store(rate, Ordering::Release);
        #[cfg(windows)]
        let slot = handoff::Handoff::default();
        let params = Config {
            device: &device,
            config: config.config(),
            feed: Feed::new(rx, state.clone()),
            #[cfg(windows)]
            slot: slot.clone(),
        };
        let stream = match config.sample_format() {
            SampleFormat::F32 => build::<f32>(params)?,
            SampleFormat::I16 => build::<i16>(params)?,
            SampleFormat::U16 => build::<u16>(params)?,
            _ => bail!("设备音频格式不受支持"),
        };
        if state.cancelled.load(Ordering::Acquire) {
            return Ok(None);
        }
        #[cfg(all(test, windows, feature = "metrics"))]
        if let Some(audit) = &self.state.audit {
            audit.mark(5);
        }
        stream.play()?;
        Ok(Some(Output {
            _stream: stream,
            _pipe: pipe,
            _source: self.source.clone(),
            #[cfg(windows)]
            device,
            #[cfg(windows)]
            config: config.config(),
            #[cfg(windows)]
            format: config.sample_format(),
            #[cfg(windows)]
            slot,
            #[cfg(windows)]
            driver: state.clone(),
        }))
    }

    /// 等到界面释放请求或默认输出改变。只在持有活动流时查询，暂停、静音和
    /// 切轨通过通道立即唤醒此线程。COM 查询不占用绘制线程或实时音频回调。
    #[cfg(windows)]
    fn wait_for_output(&self, active: &Output) -> OutputEnd {
        let mut hold: Option<std::time::Instant> = None;
        loop {
            let period = Duration::from_millis(250);
            let wait = hold.map_or(period, |until| {
                until
                    .saturating_duration_since(std::time::Instant::now())
                    .min(period)
            });
            if wait.is_zero() {
                // 即使窗口不再绘制也释放流。绝不能让超时与松手竞争时再等一轮换源。
                return OutputEnd::Expired;
            }
            match self.release.recv_timeout(wait) {
                Ok(until) => {
                    // 内置解码也可能回退到 FFmpeg，按实际管道判定。
                    if active._pipe.is_some() {
                        return OutputEnd::Expired;
                    }
                    hold.get_or_insert(until);
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return if hold.is_some_and(|until| std::time::Instant::now() >= until) {
                        OutputEnd::Expired
                    } else {
                        OutputEnd::Released
                    };
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    // 到期时直接关流，省掉可能较慢的 COM 端点枚举。
                    if hold.is_some_and(|until| std::time::Instant::now() >= until) {
                        return OutputEnd::Expired;
                    }
                }
            }
            active.slot.collect();
            let interrupted = active.driver.driver_error.load(Ordering::Acquire);
            let changed = self
                .output()
                .is_some_and(|next| !same_endpoint(&active.device, &next));
            #[cfg(all(test, feature = "metrics"))]
            let changed = changed || self.state.audit.as_ref().is_some_and(|a| a.inject_switch());
            if changed {
                return OutputEnd::Changed;
            }
            // 短暂查不到默认设备时不打断仍在工作的流。设备的确报错且无新端点
            // 可接手时沿用静音与手动重试，避免对同一故障设备反复重开。
            if interrupted {
                self.state.failed.store(true, Ordering::Release);
                return OutputEnd::Expired;
            }
        }
    }
}

impl Sink {
    pub fn new(player: &mut Player) -> Result<Self> {
        let state = Arc::new(State {
            volume: AtomicU8::new(player.gain_percent()),
            // 在启动方获取测试线程的观察者。设备线程没有设置该线程局部变量。
            #[cfg(all(test, windows, feature = "metrics"))]
            audit: device_clock::observer(),
            ..Default::default()
        });
        #[cfg(all(test, windows, feature = "metrics"))]
        if let Some(audit) = &state.audit {
            audit.mark(0);
        }
        let (tx, release) = mpsc::channel();
        let request = Request {
            source: player.source.clone(),
            codec: player.info.codec,
            start: player.origin,
            track: player.track,
            speed: player.speed,
            state: state.clone(),
            release,
        };
        let worker = match &mut player.audio_worker {
            Some(worker) => worker,
            worker => worker.insert(Worker::spawn()?),
        };
        if worker.0.send(request).is_err() {
            player.audio_worker = None;
            bail!("音频设备线程已退出");
        }
        Ok(Self {
            state,
            _release: tx,
        })
    }

    #[cfg(windows)]
    pub(super) fn hold_silent(&self) {
        // 旧音轨永久取消。复用只交换音源，绝不能在松手时重启旧队列。
        self.state.cancelled.store(true, Ordering::Release);
        let _ = self._release.send(std::time::Instant::now() + SCRUB_HOLD);
    }

    #[cfg(windows)]
    pub(super) fn replacing(&self) {
        self.state.replace.store(true, Ordering::Release);
    }

    pub fn start(&self) {
        #[cfg(all(test, windows, feature = "metrics"))]
        if let Some(audit) = &self.state.audit {
            audit.mark(6);
        }
        self.state.started.store(true, Ordering::Release);
    }

    #[cfg(windows)]
    pub(super) fn output_changed(&self) -> bool {
        self.state.reroute.load(Ordering::Acquire)
    }

    pub fn set_volume(&self, volume: u8) {
        self.state.volume.store(volume, Ordering::Relaxed);
    }

    /// 只查看当前请求的错误。已取消请求即使迟到报错，也不能让新音轨静音。
    pub fn error(&self) -> Option<&str> {
        if self.state.failed.load(Ordering::Acquire) {
            Some("音频输出中断，请检查默认设备并重新开启声音")
        } else {
            self.state.startup_error.get().map(String::as_str)
        }
    }

    /// 初始化期间尚无有效采样率，时钟固定在请求位置，不能把设备延迟计入媒体时间。
    /// Windows 等待 WASAPI 腾出对应的槽位才推进。先读停止标志，与回调发布的
    /// 最后一批已消费样本配对，避免切回墙钟时丢失音频尾部。
    pub fn elapsed(&self) -> (f64, bool) {
        let ended = self.state.stopped.load(Ordering::Acquire);
        let rate = self.state.rate.load(Ordering::Acquire);
        if rate == 0 {
            return (0., false);
        }
        (
            self.state.clock.load(Ordering::Relaxed) as f64 / rate as f64,
            ended,
        )
    }
}
struct Config<'a> {
    device: &'a cpal::Device,
    config: cpal::StreamConfig,
    feed: Feed,
    #[cfg(windows)]
    slot: handoff::Handoff,
}
struct Feed {
    playback: Playback,
    rx: Receiver<Vec<u8>>,
    state: Arc<State>,
}

impl Feed {
    fn new(rx: Receiver<Vec<u8>>, state: Arc<State>) -> Self {
        Self {
            playback: Playback::default(),
            rx,
            state,
        }
    }
}

/// CPAL 缓冲区长度与解码块长无关。保留跨回调的读指针，缺数据时
/// 填零但不前进；音轨自身的静音则随普通 PCM 一起计入播放时钟。
#[derive(Default)]
struct Playback {
    block: Vec<u8>,
    index: usize,
}
impl Playback {
    fn render<T: SizedSample + FromSample<f32>>(
        &mut self,
        buf: &mut [T],
        rx: &Receiver<Vec<u8>>,
        channels: usize,
        state: &State,
    ) -> (u64, bool) {
        if !state.started.load(Ordering::Acquire) || state.cancelled.load(Ordering::Acquire) {
            buf.fill(T::EQUILIBRIUM);
            return (0, false);
        }
        self.fill(buf, rx, channels, state.volume.load(Ordering::Relaxed))
    }

    fn fill<T: SizedSample + FromSample<f32>>(
        &mut self,
        buf: &mut [T],
        rx: &Receiver<Vec<u8>>,
        channels: usize,
        volume: u8,
    ) -> (u64, bool) {
        let gain = f32::from(volume) / 100.;
        buf.fill(T::from_sample(0.));
        let mut copied = 0usize;
        for sample in buf {
            if self.index == self.block.len() {
                match rx.try_recv() {
                    Ok(chunk) if !chunk.is_empty() && chunk.len().is_multiple_of(4 * channels) => {
                        self.block = chunk;
                        self.index = 0;
                    }
                    Err(TryRecvError::Empty) => break,
                    // 尾块先交给设备，下一次回调再报告解码结束。Windows 还需
                    // 在输出队列里确认所有媒体帧都已离开缓冲区，才能释放流。
                    _ => return ((copied / channels) as u64, copied == 0),
                }
            }
            let bytes = self.block[self.index..self.index + 4].try_into().unwrap();
            *sample = T::from_sample((f32::from_le_bytes(bytes) * gain).clamp(-1., 1.));
            self.index += 4;
            copied += 1;
        }
        ((copied / channels) as u64, false)
    }
}
#[cfg(all(test, windows, feature = "metrics"))]
mod device_clock;

#[cfg(test)]
mod minute;

#[cfg(any(windows, test))]
mod output_queue;

impl Feed {
    /// 处理一次完整设备写入。测试可以在没有系统时间戳的情况下复现首回调就被取消的情况。
    /// driver 随物理流存活，当前音轨的状态随换源独立更新。
    fn write_callback<T: SizedSample + FromSample<f32>>(
        &mut self,
        buf: &mut [T],
        channels: usize,
        _info: Option<&cpal::OutputCallbackInfo>,
        #[cfg(windows)] queue: &mut output_queue::OutputQueue,
        #[cfg(windows)] driver: &State,
    ) {
        let Feed {
            playback,
            rx,
            state,
        } = self;
        #[cfg(all(test, windows, feature = "metrics"))]
        if let Some(audit) = &state.audit {
            audit.mark(7);
        }
        // 即使增益非零，授权前也不能读取第一个块，尤其不能消耗容器剪辑表的前导静音。
        let (frames, finished) = playback.render(buf, rx, channels, state);
        if state.cancelled.load(Ordering::Acquire) {
            buf.fill(T::EQUILIBRIUM);
            #[cfg(all(test, windows, feature = "metrics"))]
            if let Some(audit) = &state.audit {
                audit.cancelled_write(buf);
            }
            // 即使第一次回调时原请求已取消，WASAPI 仍会提交整块静音。
            // 记录物理缓冲占位，但不能把旧音轨的消费归到下一次请求。
            #[cfg(windows)]
            if queue.advance(buf.len() / channels, 0, false).is_none() {
                driver.driver_error.store(true, Ordering::Release);
            }
            return;
        }
        #[cfg(all(test, windows, feature = "metrics"))]
        if let Some(audit) = &state.audit {
            audit.check(buf, _info.expect("设备测量需要 CPAL 回调时间戳"));
        }
        // 本次写入的尾帧尚未交给 WASAPI。若立刻更新时钟，UI 可能在 CPAL
        // 调用 ReleaseBuffer 之前就判定片尾并关闭该流。
        #[cfg(windows)]
        let (frames, finished) = {
            let Some(progress) = queue.advance(buf.len() / channels, frames, finished) else {
                buf.fill(T::EQUILIBRIUM);
                driver.driver_error.store(true, Ordering::Release);
                state.failed.store(true, Ordering::Release);
                return;
            };
            #[cfg(all(test, feature = "metrics"))]
            if let Some(audit) = &state.audit {
                audit.observe_queue(frames, progress.0, queue.pending);
            }
            progress
        };
        state.clock.fetch_add(frames, Ordering::Relaxed);
        if finished {
            state.stopped.store(true, Ordering::Release);
        }
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    Config {
        device,
        config,
        mut feed,
        #[cfg(windows)]
        slot,
    }: Config<'_>,
) -> Result<cpal::Stream> {
    let error = feed.state.clone();
    #[cfg(windows)]
    let driver = error.clone();
    let channels = usize::from(config.channels);
    #[cfg(windows)]
    let mut queue = output_queue::OutputQueue::new(config.sample_rate.0);
    Ok(device.build_output_stream(
        &config,
        move |buf: &mut [T], _info| {
            #[cfg(windows)]
            slot.adopt(&mut feed, &mut queue);
            feed.write_callback(
                buf,
                channels,
                Some(_info),
                #[cfg(windows)]
                &mut queue,
                #[cfg(windows)]
                &driver,
            );
        },
        move |_| {
            #[cfg(all(test, windows, feature = "metrics"))]
            if let Some(audit) = &error.audit {
                audit.failed.store(true, Ordering::Release);
            }
            #[cfg(windows)]
            error.driver_error.store(true, Ordering::Release);
            #[cfg(not(windows))]
            error.failed.store(true, Ordering::Release);
        },
        None,
    )?)
}

/// 读取原采样率下的峰值，保留短于一个显示像素的瞬态。这里只对单独
/// 音频文件调用，避免把带音轨的视频误判成纯音频。
pub fn poster(path: &Path) -> Result<(Info, egui::ColorImage)> {
    let mut decoder = Decoder::try_from(File::open(path)?)?;
    let seconds = decoder
        .total_duration()
        .context("音频时长未知")?
        .as_secs_f64();
    let rate = f64::from(decoder.sample_rate());
    let channels = usize::from(decoder.channels());
    anyhow::ensure!(
        seconds > 0.
            && seconds <= 86400.
            && rate > 0.
            && rate <= 384000.
            && (1..=32).contains(&channels),
        "无效的音频规格"
    );
    let info = Info {
        size: [1024, 320],
        video: false,
        tracks: super::Tracks::SINGLE,
        seconds,
        fps: 0.,
        variable: false,
        codec: Codec::Symphonia,
    };
    let w = info.size[0];
    let mut peaks = vec![0f32; w];
    let mut frames = 0usize;
    while let Some(first) = decoder.next() {
        let col = (frames as f64 * w as f64 / (rate * seconds)) as usize;
        let peak = &mut peaks[col.min(w - 1)];
        *peak = peak.max(first.abs());
        for _ in 1..channels {
            *peak = peak.max(decoder.next().context("音轨末尾样本不完整")?.abs());
        }
        frames += 1;
    }
    anyhow::ensure!(frames > 0, "空音频");
    Ok((info, draw_waveform(info, peaks)))
}

/// 在后台转换为声卡的采样率和通道数，使用与兼容解码器相同的有界队列。
/// 关闭窗口或跳转会丢弃接收端，旧线程最多再转换一个音频块就退出。
#[cfg(test)]
pub(crate) fn samples(
    path: &Path,
    start: f64,
    rate: u32,
    channels: u16,
) -> Result<Receiver<Vec<u8>>> {
    track_samples(path, start, rate, channels, 0)
}

/// 要求指定的音轨真实存在。不能在解码器降级时偷偷切回第一轨。
pub(super) fn track_samples(
    path: &Path,
    start: f64,
    rate: u32,
    channels: u16,
    track: usize,
) -> Result<Receiver<Vec<u8>>> {
    if path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "mp4" | "m4v" | "mov"))
    {
        let (audio, discard) = super::aac::Aac::open(path, start, track, rate)?;
        return convert(audio.rate, audio.channels, audio, rate, channels, discard);
    }
    anyhow::ensure!(track == 0, "此音轨需要兼容解码器");
    let mut decoder = Decoder::try_from(File::open(path)?)?;
    if start > 0. {
        decoder
            .try_seek(Duration::from_secs_f64(start))
            .map_err(|e| anyhow::anyhow!("音频定位失败 · {e}"))?;
    }
    convert(
        decoder.sample_rate(),
        decoder.channels(),
        decoder,
        rate,
        channels,
        0,
    )
}

fn convert(
    input_rate: u32,
    input_channels: u16,
    decoder: impl Iterator<Item = f32> + Send + 'static,
    rate: u32,
    channels: u16,
    discard: usize,
) -> Result<Receiver<Vec<u8>>> {
    // 必须在整条固定采样率的音轨上保持相位。逐包创建转换器会在每包
    // 末尾丢失插值样本，播放时钟越走越快，最终使视频和声音不同步。
    anyhow::ensure!(input_rate > 0 && input_channels > 0, "音频规格无效");
    let continuous = SampleRateConverter::new(decoder, input_rate, rate, input_channels);
    // discard 是输出帧数，先按输入通道跳过完整的交错帧，再映射为设备声道。
    let continuous = continuous.skip(discard * usize::from(input_channels));
    let mut stream = ChannelCountConverter::new(continuous, input_channels, channels);
    let (tx, rx) = std::sync::mpsc::sync_channel(8);
    std::thread::spawn(move || {
        loop {
            let block = stream
                .by_ref()
                .take(1024 * usize::from(channels))
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>();
            if block.is_empty() || tx.send(block).is_err() {
                break;
            }
        }
    });
    Ok(rx)
}

#[cfg(test)]
#[test]
fn vfr_callback_counts_only_submitted_frames() {
    let (tx, rx) = std::sync::mpsc::sync_channel(2);
    let mut state = Playback::default();
    let mut buf = [1f32; 6];
    assert_eq!(state.fill(&mut buf, &rx, 2, 100), (0, false));
    assert_eq!(buf, [0.; 6]);
    for chunk in [[0f32, 0., -2., 2.], [0.1, 0.2, 0.3, 0.4]] {
        tx.send(chunk.into_iter().flat_map(f32::to_le_bytes).collect())
            .unwrap();
    }
    drop(tx);
    assert_eq!(state.fill(&mut buf, &rx, 2, 100), (3, false));
    assert_eq!(buf, [0., 0., -1., 1., 0.1, 0.2]);
    assert_eq!(state.fill(&mut buf, &rx, 2, 100), (1, false));
    assert_eq!(buf, [0.3, 0.4, 0., 0., 0., 0.]);
    assert_eq!(state.fill(&mut buf, &rx, 2, 100), (0, true));
}

/// 显式指定的三脉冲 Opus 样例。真实 FFmpeg 管道和设备回调间只替换输出端，
/// 不打开声卡。回调每次读取 480 帧，特意与 1024 帧的生产块错开，检查尾块。
#[cfg(all(test, windows, feature = "metrics"))]
#[test]
#[ignore = "需要 Windows 计量器、FFmpeg 和三脉冲 Opus 样例"]
fn external_audio_waveform_and_playback() -> Result<()> {
    use crate::metrics::Meter;
    use anyhow::ensure;
    use std::{path::PathBuf, time::Instant};
    let path = PathBuf::from(std::env::var_os("BETTER_CUI_TEST_OPUS").context("需要测试 Opus")?);
    ensure!(
        !super::internal_only() && path.extension().is_some_and(|ext| ext == "opus"),
        "需要允许外部解码并提供测试 .opus"
    );
    let (plain, original) = super::local(&path)?;
    let (wave, measured) = super::local_for_replay(&path)?;
    assert!(
        measured
            .media
            .is_some_and(|m| m.codec == Codec::Ffmpeg && m.has_audio() && !m.video)
    );
    assert_eq!(wave.resolution(), plain.resolution());
    assert_eq!(wave.pixels(), plain.pixels());
    // 静音也有一条中心线。在中心线上方检查三个脉冲的横坐标，避免两份
    // 同样空白的波形被逐像素相同的断言误判为通过。
    let info = measured.media.unwrap();
    let [width, height] = info.size;
    let scan = (height / 2 - 32) * width;
    for frame in [12000., 84000., 155000.] {
        let x = (frame * width as f64 / (48000. * info.seconds)) as usize;
        assert!(
            wave.pixels()[scan + x - 1..=scan + x + 1]
                .iter()
                .any(|c| *c != wave.pixels()[0])
        );
    }
    for (stage, start) in [("audio_play", 0usize), ("audio_seek", 48000)] {
        let seconds = start as f64 / 48000.;
        // 若未来原生解码器已经支持 Opus，测试必须提示更换样例，不能把主动
        // 强制的子进程算作播放时真正使用的解码器。
        ensure!(
            samples(&measured.path, seconds, 48000, 2).is_err(),
            "该格式已走原生解码"
        );
        let mut meter = Meter::new()?;
        meter.prepare_decoder()?;
        meter.sample()?;
        let (mut pipe, rx) = Pipe::audio(&measured.path, seconds, 48000, 2, 0)?;
        let mut playback = Playback::default();
        let mut buf = [0f32; 960];
        let mut total = 0;
        let mut peaks = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let active = pipe.sample_audio(&mut meter, total == 0)?;
            meter.sample()?;
            let (frames, ended) = playback.fill(&mut buf, &rx, 2, 100);
            let frames = frames as usize;
            for (i, pair) in buf[..2 * frames].chunks_exact(2).enumerate() {
                assert!(pair[0].is_finite() && pair[0] == pair[1]);
                if pair[0].abs() > 0.16 {
                    peaks.push(i + total);
                }
            }
            assert!(buf[2 * frames..].iter().all(|v| *v == 0.));
            total += frames;
            ensure!(
                total <= 156000 && Instant::now() < deadline,
                "样例超长或解码超时"
            );
            if ended && !active {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(total, 156000 - start);
        let expected = [12000usize, 84000, 155000]
            .into_iter()
            .filter_map(|i| i.checked_sub(start))
            .collect::<Vec<_>>();
        assert_eq!(peaks, expected);
        meter.report_startup(stage)?;
        println!("{stage} frames={total} impulses={peaks:?} tail=ok output_device=false");
    }
    for src in [original, measured] {
        let copy = src.path.to_path_buf();
        assert!(copy != path && copy.is_file());
        drop(src);
        assert!(!copy.try_exists()?);
    }
    println!(
        "waveform_pixels={} match=true temp_files_released=2",
        wave.pixels().len()
    );
    Ok(())
}

#[cfg(test)]
#[test]
fn speed_gain_changes_inside_pcm_block_without_clock_reset() {
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(
        [0.5f32, -0.5]
            .repeat(101)
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect(),
    )
    .unwrap();
    drop(tx);
    let mut state = Playback::default();
    for volume in 0..=100 {
        let mut buf = [1f32; 2];
        assert_eq!(state.fill(&mut buf, &rx, 2, volume), (1, false));
        let expected = f32::from(volume) / 200.;
        assert_eq!(buf, [expected, -expected]);
    }
    assert_eq!(state.fill(&mut [0f32; 2], &rx, 2, 100), (0, true));
}

/// 用合成片的 AAC 音轨模拟展开的音频结果。拦截设备请求，不向系统输出。
/// 验证静音时改音量不会意外开声，零增益仍消费 PCM，且更改增益不重建流。
#[test]
fn history_audio_volume_and_mute_are_independent() -> Result<()> {
    let (_, mut source) =
        super::local(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/timing.mp4"))?;
    source.media.as_mut().unwrap().video = false;
    let mut p = Player::job_result(Arc::new(source), 160);
    assert!(p.job_controls && p.gain_percent() == 100 && !p.muted && !p.playing);
    let (tx, requests) = mpsc::channel();
    p.audio_worker = Some(Worker(tx));
    let ctx = egui::Context::default();
    p.update(&ctx);
    assert!(requests.try_recv().is_err());
    p.set_muted(true);
    p.toggle();
    // 在静音播放中拖动同一条 egui 滑轨。用轨道起点和实际布局宽度取点，
    // 验证最小值、半幅、最大值和释放后都不会隐式解除静音。
    let drag = |player: &mut Player, events| {
        let mut rail = egui::Rect::NOTHING;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(360., 80.),
            )),
            events,
            ..Default::default()
        };
        ctx.run_ui(raw, |ui| {
            ui.horizontal(|ui| {
                let start = ui.next_widget_position();
                player.volume_slider(ui);
                let size = egui::vec2(ui.spacing().slider_width, 0.);
                rail = egui::Rect::from_min_size(start, size);
            });
        })
        .textures_delta
        .clear();
        rail
    };
    let rail = drag(&mut p, vec![]);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let start = rail.left_center() + egui::vec2(2., 0.);
    let end = rail.right_center() - egui::vec2(2., 0.);
    drag(
        &mut p,
        vec![egui::Event::PointerMoved(start), button(start, true)],
    );
    assert!(p.muted && p.volume == 0);
    drag(&mut p, vec![egui::Event::PointerMoved(rail.center())]);
    assert!(p.muted && p.volume == 50);
    drag(&mut p, vec![egui::Event::PointerMoved(end)]);
    drag(&mut p, vec![button(end, false)]);
    assert!(p.muted && p.volume == 100);
    for value in [0, 1, 50, 100, 37] {
        p.set_volume(value);
        p.update(&ctx);
        assert!(p.muted && requests.try_recv().is_err());
    }
    p.set_muted(false);
    p.update(&ctx);
    let first = requests.try_recv()?;
    assert_eq!(first.state.volume.load(Ordering::Acquire), 37);
    let (tx, rx) = mpsc::channel();
    let mut playback = Playback::default();
    for value in [0, 1, 37, 99, 100] {
        p.set_volume(value);
        assert!(!p.muted && requests.try_recv().is_err());
        tx.send(0.5f32.to_le_bytes().to_vec()).unwrap();
        let mut out = [0f32; 1];
        assert_eq!(playback.render(&mut out, &rx, 1, &first.state), (1, false));
        assert_eq!(out[0], f32::from(value) / 200.);
    }
    Ok(())
}

/// 用真实通道拦住打开设备的请求，不依赖物理声卡。迟到的回调和错误不能继续控制播放器。
#[test]
fn pending_device_switch_rejects_stale_clock_and_recovers() -> Result<()> {
    let (_, mut source) =
        super::local(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/timing.mp4"))?;
    // 仅借用文件的生命周期，测试专注于声音时钟，不启动视频线程。
    let info = source.media.as_mut().unwrap();
    info.video = false;
    info.tracks.count = 2;
    info.tracks.default = 0;
    let mut p = Player::new(Arc::new(source), 160);
    let (tx, rx) = mpsc::channel();
    p.audio_worker = Some(Worker(tx));
    let ctx = egui::Context::default();
    p.set_volume(0);
    p.set_muted(false);
    p.seek(0.5);
    p.update(&ctx);
    let old = rx.try_recv()?;
    // 即使墙钟前进一分钟，未收到任何样本之前也不能自动结束或跳过片头。
    p.clock = Some(std::time::Instant::now() - Duration::from_secs(60));
    p.update(&ctx);
    assert_eq!(p.position(), 0.5);
    p.select_track(1);
    assert!(old.state.cancelled.load(Ordering::Acquire));
    assert!(matches!(
        old.release.try_recv(),
        Err(TryRecvError::Disconnected)
    ));
    p.update(&ctx);
    let current = rx.try_recv()?;
    assert_eq!((current.start, current.track), (0.5, 1));
    old.state.startup_error.set("过期设备".to_owned()).unwrap();
    old.state.clock.store(48000, Ordering::Relaxed);
    p.set_volume(3);
    p.update(&ctx);
    assert_eq!(current.state.volume.load(Ordering::Acquire), 30);
    assert!(p.error.is_empty() && !p.muted && p.position() == 0.5);
    current.state.rate.store(48000, Ordering::Release);
    current.state.clock.store(12000, Ordering::Release);
    p.update(&ctx);
    assert_eq!(p.position(), 0.75);
    current.state.failed.store(true, Ordering::Release);
    p.update(&ctx);
    assert!(p.audio.is_none() && p.muted && p.error.contains("音频输出中断"));
    assert_eq!(p.position(), 0.75);
    assert!(p.playing && p.clock.is_some());
    p.set_muted(false);
    p.update(&ctx);
    let retry = rx.try_recv()?;
    assert!(p.error.is_empty());
    retry
        .state
        .startup_error
        .set("设备不可用".to_owned())
        .unwrap();
    p.update(&ctx);
    assert!(p.muted && p.error.contains("设备不可用") && p.position() == 0.75);
    Ok(())
}

/// 不打开声卡，模拟 48 kHz 蓝牙耳机切换到 44.1 kHz 音箱。特意在两次界面刷新
/// 之间交付声音，避免错误地从上次显示的位置开始重播或按新设备采样率解释旧时钟。
#[cfg(windows)]
#[test]
fn default_output_change_settles_old_clock_and_respects_short_track() -> Result<()> {
    let (_, mut source) =
        super::local(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/timing.mp4"))?;
    let info = source.media.as_mut().unwrap();
    info.video = false;
    info.tracks.count = 2;
    info.tracks.default = 1;
    let mut p = Player::new(Arc::new(source), 160);
    let (tx, rx) = mpsc::channel();
    p.audio_worker = Some(Worker(tx));
    let ctx = egui::Context::default();
    p.set_volume(4);
    p.set_speed(Speed::Double);
    p.seek(0.25);
    p.update(&ctx);
    let old = rx.try_recv()?;
    old.state.rate.store(48000, Ordering::Release);
    old.state.clock.store(6000, Ordering::Release);
    old.state.reroute.store(true, Ordering::Release);
    p.update(&ctx);
    let new = rx.try_recv()?;
    assert!(old.state.cancelled.load(Ordering::Acquire));
    assert_eq!((p.position(), new.start, new.track), (0.5, 0.5, 1));
    assert_eq!(new.speed, Speed::Double);
    assert_eq!(new.state.volume.load(Ordering::Acquire), 40);
    old.state.failed.store(true, Ordering::Release);
    old.state.clock.store(96000, Ordering::Release);
    new.state.rate.store(44100, Ordering::Release);
    new.state.clock.store(11025, Ordering::Release);
    p.update(&ctx);
    assert_eq!(p.position(), 1.);
    assert!(!p.muted && p.error.is_empty());
    // 较短音轨恰在换设备时彻底耗尽。后续画面走墙钟，不能重开音频。
    new.state.stopped.store(true, Ordering::Release);
    new.state.reroute.store(true, Ordering::Release);
    p.update(&ctx);
    p.update(&ctx);
    assert!(p.audio.is_none() && p.clock.is_some() && p.playing);
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    Ok(())
}

/// 直接在内存里模拟提前到达的回调。用非零增益和无符号样本，能发现误消费或把
/// 二进制零当静音的错误。真正的设备测试单独运行且始终强制静音。
#[test]
fn preroll_retains_pcm_and_uses_device_silence() {
    let state = State::default();
    state.volume.store(100, Ordering::Relaxed);
    state.rate.store(48000, Ordering::Release);
    let (tx, rx) = mpsc::channel();
    tx.send(
        [0.5f32, -0.5, 0.25, -0.25]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect(),
    )
    .unwrap();
    drop(tx);
    let mut p = Playback::default();
    let mut buf = [0u16; 2];
    for _ in 0..3 {
        assert_eq!(p.render(&mut buf, &rx, 2, &state), (0, false));
        assert_eq!(buf, [32768; 2]);
    }
    state.started.store(true, Ordering::Release);
    let mut buf = [0f32; 2];
    assert_eq!(p.render(&mut buf, &rx, 2, &state), (1, false));
    assert_eq!(buf, [0.5, -0.5]);
    state.cancelled.store(true, Ordering::Release);
    assert_eq!(p.render(&mut buf, &rx, 2, &state), (0, false));
    assert_eq!(buf, [0., 0.]);
}

#[test]
fn prepared_request_cancelled_before_resume() -> Result<()> {
    let (_, mut source) =
        super::local(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/timing.mp4"))?;
    source.media.as_mut().unwrap().tracks = super::Tracks::SINGLE;
    let mut player = Player::new(Arc::new(source), 160);
    let (tx, rx) = mpsc::channel();
    player.audio_worker = Some(Worker(tx));
    player.set_muted(false);
    player.seek(0.3);
    player.prepare_audio();
    player.prepare_audio();
    let first = rx.try_recv()?;
    assert!(rx.try_recv().is_err() && !first.state.started.load(Ordering::Acquire));
    player.seek(0.7);
    player.prepare_audio();
    assert!(first.state.cancelled.load(Ordering::Acquire));
    let second = rx.try_recv()?;
    assert_eq!(second.start, 0.7);
    player.toggle();
    player.prepare_audio();
    assert!(second.state.cancelled.load(Ordering::Acquire));
    assert!(player.audio.is_none() && rx.try_recv().is_err());
    Ok(())
}

/// 不打开系统设备，使用独立请求队列验证点击后的同一帧已开始预热。
#[test]
fn controls_preroll_is_early_but_cannot_consume_media() -> Result<()> {
    let (_, mut source) =
        super::local(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/timing.mp4"))?;
    source.media.as_mut().unwrap().tracks = super::Tracks::SINGLE;
    let mut player = Player::new(Arc::new(source), 640);
    let (tx, rx) = mpsc::channel();
    player.audio_worker = Some(Worker(tx));
    let ctx = egui::Context::default();
    let draw = |p: &mut Player| {
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| p.controls(ui));
    };
    draw(&mut player);
    assert!(rx.try_recv().is_err());
    player.set_muted(false);
    // 下一次无指针输入的 draw 会结束拖动并提交当前位置。
    // 先在拖动未结束时验证预热入口，随后让控件自身执行定位。
    player.scrub_to(0.5, &ctx);
    player.prepare_audio();
    assert!(rx.try_recv().is_err());
    draw(&mut player);
    draw(&mut player);
    let pending = rx.try_recv()?;
    assert_eq!(pending.start, 0.5);
    assert!(rx.try_recv().is_err() && !pending.state.started.load(Ordering::Acquire));
    player.toggle();
    draw(&mut player);
    assert!(rx.try_recv().is_err() && pending.state.cancelled.load(Ordering::Acquire));
    Ok(())
}
