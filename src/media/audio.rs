//! 仅在用户启用声音时打开系统默认输出设备。音频线程只从有界队列
//! 取样，缺数据时送静音，不做文件或进程操作，也不改变系统音量。
use super::{
    Codec, Info, Player,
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
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
        mpsc::{Receiver, TryRecvError},
    },
};

/// 生产播放器和不打开声卡的回归测试共用同一条选轨路径。持有外部管道
/// 直到声音接收端释放，切换时不能把旧管道的数据送进新轨。
type Decoded = (Option<Pipe>, Receiver<Vec<u8>>);

pub(super) fn decode_track(player: &Player, rate: u32, channels: u16) -> Result<Decoded> {
    let path = &player.source.path;
    let start = player.origin;
    let track = player.track;
    // 外部探测的容器可能交织多个音频流和视频包。通用音频文件读取器没有
    // 容器级轨道选择与时间偏移，不能把 0 号音轨当成独立的音频文件打开。
    if player.info.codec == Codec::Ffmpeg {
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

pub struct Sink {
    _stream: cpal::Stream,
    _pipe: Option<Pipe>,
    clock: Arc<AtomicU64>,
    stopped: Arc<AtomicBool>,
    rate: u32,
    volume: Arc<AtomicU8>,
}
impl Sink {
    pub fn new(player: &Player) -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .context("未找到音频设备")?;
        let config = device.default_output_config()?;
        let rate = config.sample_rate().0;
        let (pipe, rx) = decode_track(player, rate, config.channels())?;
        let rx = player.speed.stream(rx, rate, config.channels());
        let volume = Arc::new(AtomicU8::new(player.volume));
        let clock = Arc::new(AtomicU64::new(0));
        let stopped = Arc::new(AtomicBool::new(false));
        let params = (
            &device,
            config.config(),
            rx,
            clock.clone(),
            stopped.clone(),
            volume.clone(),
        );
        let stream = match config.sample_format() {
            SampleFormat::F32 => build::<f32>(params)?,
            SampleFormat::I16 => build::<i16>(params)?,
            SampleFormat::U16 => build::<u16>(params)?,
            _ => bail!("设备音频格式不受支持"),
        };
        stream.play()?;
        Ok(Self {
            _stream: stream,
            _pipe: pipe,
            clock,
            stopped,
            rate,
            volume,
        })
    }
    pub fn set_volume(&self, volume: u8) {
        self.volume.store(volume, Ordering::Relaxed);
    }
    /// 即使已经读到文件尾也返回最终提交的样本数。先读停止标志，
    /// 与回调发布的最后一个块配对，避免切回墙钟时丢失末尾的播放时间。
    pub fn elapsed(&self) -> (f64, bool) {
        let ended = self.stopped.load(Ordering::Acquire);
        (
            self.clock.load(Ordering::Relaxed) as f64 / self.rate as f64,
            ended,
        )
    }
}
type Config<'a> = (
    &'a cpal::Device,
    cpal::StreamConfig,
    Receiver<Vec<u8>>,
    Arc<AtomicU64>,
    Arc<AtomicBool>,
    Arc<AtomicU8>,
);
/// CPAL 缓冲区长度与解码块长无关。保留跨回调的读指针，缺数据时
/// 填零但不前进；音轨自身的静音则随普通 PCM 一起计入播放时钟。
#[derive(Default)]
struct Playback {
    block: Vec<u8>,
    index: usize,
}
impl Playback {
    fn fill<T: SizedSample + FromSample<f32>>(
        &mut self,
        buf: &mut [T],
        rx: &Receiver<Vec<u8>>,
        channels: usize,
        volume: u8,
    ) -> (u64, bool) {
        let gain = f32::from(volume) / 10.;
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
                    // 尾块先交给设备，下一次回调再通知 UI 可以释放流。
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

fn build<T: SizedSample + FromSample<f32>>(
    (device, config, rx, clock, stop, volume): Config<'_>,
) -> Result<cpal::Stream> {
    let mut playback = Playback::default();
    let error = stop.clone();
    let channels = usize::from(config.channels);
    // 仅测试程序挂接输出前的静音检查。在线程创建处取得引用，回调中不访问 TLS。
    #[cfg(all(test, windows, feature = "metrics"))]
    let audit = device_clock::observer();
    #[cfg(all(test, windows, feature = "metrics"))]
    let failure = audit.clone();
    Ok(device.build_output_stream(
        &config,
        move |buf: &mut [T], _info| {
            let (frames, finished) =
                playback.fill(buf, &rx, channels, volume.load(Ordering::Relaxed));
            #[cfg(all(test, windows, feature = "metrics"))]
            if let Some(audit) = &audit {
                audit.check(buf, _info);
            }
            clock.fetch_add(frames, Ordering::Relaxed);
            if finished {
                stop.store(true, Ordering::Release);
            }
        },
        move |_| {
            #[cfg(all(test, windows, feature = "metrics"))]
            if let Some(audit) = &failure {
                audit.failed.store(true, Ordering::Release);
            }
            error.store(true, Ordering::Release);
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
        let audio = super::aac::Aac::open(path, start, track)?;
        return convert(audio.rate, audio.channels, audio, rate, channels);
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
    )
}

fn convert(
    input_rate: u32,
    input_channels: u16,
    decoder: impl Iterator<Item = f32> + Send + 'static,
    rate: u32,
    channels: u16,
) -> Result<Receiver<Vec<u8>>> {
    // 必须在整条固定采样率的音轨上保持相位。逐包创建转换器会在每包
    // 末尾丢失插值样本，播放时钟越走越快，最终使视频和声音不同步。
    anyhow::ensure!(input_rate > 0 && input_channels > 0, "音频规格无效");
    let continuous = SampleRateConverter::new(decoder, input_rate, rate, input_channels);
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
    assert_eq!(state.fill(&mut buf, &rx, 2, 10), (0, false));
    assert_eq!(buf, [0.; 6]);
    for chunk in [[0f32, 0., -2., 2.], [0.1, 0.2, 0.3, 0.4]] {
        tx.send(chunk.into_iter().flat_map(f32::to_le_bytes).collect())
            .unwrap();
    }
    drop(tx);
    assert_eq!(state.fill(&mut buf, &rx, 2, 10), (3, false));
    assert_eq!(buf, [0., 0., -1., 1., 0.1, 0.2]);
    assert_eq!(state.fill(&mut buf, &rx, 2, 10), (1, false));
    assert_eq!(buf, [0.3, 0.4, 0., 0., 0., 0.]);
    assert_eq!(state.fill(&mut buf, &rx, 2, 10), (0, true));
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
            let (frames, ended) = playback.fill(&mut buf, &rx, 2, 10);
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
            .repeat(11)
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect(),
    )
    .unwrap();
    drop(tx);
    let mut state = Playback::default();
    for volume in 0..=10 {
        let mut buf = [1f32; 2];
        assert_eq!(state.fill(&mut buf, &rx, 2, volume), (1, false));
        let expected = f32::from(volume) / 20.;
        assert_eq!(buf, [expected, -expected]);
    }
    assert_eq!(state.fill(&mut [0f32; 2], &rx, 2, 10), (0, true));
}
