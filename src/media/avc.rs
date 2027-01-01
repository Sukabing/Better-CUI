//! 固定和可变帧率 H.264 MP4 的进程内路径。封装、时间表和像素处理共用，
//! OpenH264 与可选的 Windows 软件解码器都只交付 CPU 上的 YUV 平面。
#[cfg(test)]
#[path = "avc_checks.rs"]
mod checks;
#[path = "avc_orientation.rs"]
mod orientation;
#[cfg(test)]
#[path = "avc_orientation_tests.rs"]
mod orientation_tests;
#[cfg(all(windows, target_arch = "x86_64"))]
#[path = "avc_windows.rs"]
mod system;
use orientation::Orientation;
#[path = "avc_parts.rs"]
mod parts;
#[cfg(target_arch = "x86_64")]
#[path = "avc_reduce.rs"]
mod reduce;
use super::*;
use anyhow::Context;
use mp4::{Mp4Reader, TrackType};
use openh264::{
    decoder::{DecodeOptions, DecodedYUV, Decoder, Flush},
    formats::YUVSource,
};
use std::{
    fs::File,
    io::BufReader,
    sync::atomic::{AtomicBool, Ordering},
};

/// 两个软件解码器都从同步包开始，第一包前补一次 SPS/PPS。
/// 不在每次提交时重新分配 NAL 缓冲区。
struct AnnexB {
    bytes: Vec<u8>,
    length: usize,
    first: bool,
}
impl AnnexB {
    fn new(t: &mp4::Mp4Track) -> Result<Self> {
        let table = &t.trak.mdia.minf.stbl;
        let config = &table.stsd.avc1.as_ref().unwrap().avcc;
        let length = usize::from(config.length_size_minus_one) + 1;
        ensure!((1..=4).contains(&length), "无效的 NAL 前缀");
        let mut packet = vec![];
        for nal in config
            .sequence_parameter_sets
            .iter()
            .chain(&config.picture_parameter_sets)
        {
            packet.extend_from_slice(&[0, 0, 0, 1]);
            packet.extend_from_slice(&nal.bytes);
        }
        Ok(Self {
            bytes: packet,
            length,
            first: true,
        })
    }
    /// 只略过完全由非参考普通切片组成的访问单元。0x01 同时要求
    /// forbidden_zero_bit 和 nal_ref_idc 为零，不能用帧类型 B 代替此判定。
    /// 多切片逐一验证。任何参数集、SEI、分区、填充或损坏的前缀均走常规解析。
    fn disposable(mut bytes: &[u8], length: usize) -> bool {
        if bytes.is_empty() {
            return false;
        }
        while !bytes.is_empty() {
            let Some((prefix, rest)) = bytes.split_at_checked(length) else {
                return false;
            };
            let size = prefix
                .iter()
                .fold(0usize, |s, &v| (s << 8) | usize::from(v));
            if size < 2 || size > rest.len() || rest[0] != 0x01 {
                return false;
            }
            bytes = &rest[size..];
        }
        true
    }

    /// MP4 用一基包号，时间表给的是零基排他上界。第一包还要发送 SPS/PPS，
    /// 即使容器把它标作普通帧也不能省略。两条软件路径用同一套规则。
    fn omit(&self, number: u32, limit: usize, frame: &mp4::Mp4Sample) -> bool {
        !self.first
            && number as usize <= limit
            && !frame.is_sync
            && Self::disposable(&frame.bytes, self.length)
    }

    fn pack(&mut self, frame: &mp4::Mp4Sample) -> Result<&[u8]> {
        let packet = &mut self.bytes;
        let length = self.length;
        if !self.first {
            packet.clear();
        }
        self.first = false;
        let mut rest = frame.bytes.as_ref();
        // avcC 包为大端长度前缀，OpenH264 接收 Annex B 起始码。
        while !rest.is_empty() {
            ensure!(rest.len() >= length, "截断的 NAL 前缀");
            let size = rest[..length]
                .iter()
                .fold(0usize, |a, &v| (a << 8) | usize::from(v));
            rest = &rest[length..];
            ensure!(size > 0 && size <= rest.len(), "截断的 NAL");
            packet.extend_from_slice(&[0, 0, 0, 1]);
            packet.extend_from_slice(&rest[..size]);
            rest = &rest[size..];
        }
        Ok(packet)
    }
}

struct Movie {
    reader: Mp4Reader<BufReader<File>>,
    id: u32,
    count: u32,
    times: timeline::Timeline,
    info: Info,
    orientation: Orientation,
}
impl Movie {
    fn open(file: File) -> Result<Self> {
        let length = file.metadata()?.len();
        let reader = Mp4Reader::read_header(BufReader::new(file), length)?;
        let mut tracks = reader
            .tracks()
            .values()
            .filter(|t| matches!(t.track_type(), Ok(TrackType::Video)));
        let t = tracks.next().context("没有视频轨道")?;
        ensure!(
            tracks.next().is_none() && t.trafs.is_empty(),
            "使用兼容解码器读取多轨或分片视频"
        );
        let stbl = &t.trak.mdia.minf.stbl;
        let avc = stbl.stsd.avc1.as_ref().context("不是 AVC 视频")?;
        ensure!(
            matches!(avc.avcc.avc_profile_indication, 66 | 77 | 88 | 100),
            "需要其它 AVC 配置"
        );
        let encoded = [t.width() as usize, t.height() as usize];
        let m = &t.trak.tkhd.matrix;
        ensure!(
            encoded.iter().all(|v| *v > 0 && *v <= 4096 && *v % 2 == 0),
            "画面尺寸需要兼容路径"
        );
        ensure!(
            m.u == 0 && m.v == 0 && m.w == 1 << 30,
            "视频轨道包含透视变换，需要兼容路径"
        );
        let orientation = Orientation::read([m.a, m.b, m.c, m.d])?;
        let size = orientation.dimensions(encoded);
        let count = t.sample_count();
        let id = t.track_id();
        let times = timeline::Timeline::read(t, reader.timescale())?;
        let seconds = times.seconds;
        let fps = times.starts.len() as f64 / seconds;
        ensure!((0.1..=240.).contains(&fps), "异常平均帧率");
        let tracks = super::Tracks::mp4(&reader);
        Ok(Self {
            reader,
            id,
            count,
            orientation,
            info: Info {
                size,
                fps,
                seconds,
                video: true,
                tracks,
                codec: Codec::OpenH264,
                variable: times.variable,
            },
            times,
        })
    }
    fn run(
        &mut self,
        seconds: f64,
        cancel: &AtomicBool,
        emit: impl FnMut(f64, &DecodedYUV<'_>) -> bool,
    ) -> Result<()> {
        self.run_until(seconds, self.count, cancel, emit)
    }

    /// 仅在安全同步点截断包序列。到达边界后仍须排空解码器的 B 帧。
    fn run_until(
        &mut self,
        seconds: f64,
        last: u32,
        cancel: &AtomicBool,
        mut emit: impl FnMut(f64, &DecodedYUV<'_>) -> bool,
    ) -> Result<()> {
        let mut packet = AnnexB::new(&self.reader.tracks()[&self.id])?;
        // MP4 帧号从 1 开始。定位到目标之前最近的同步帧，重建预测参考，
        // 不把解码顺序的 B 帧直接当作显示顺序。
        let (start, anchor) = self.times.seek(seconds);
        let first = anchor as u32 + 1;
        let skip_before = self.times.preroll_limit(start);
        let mut index = anchor;
        let mut decoder = Decoder::new()?;
        let mut present = |frame: DecodedYUV<'_>, index: &mut usize| -> Result<bool> {
            let current = *index;
            *index += 1;
            if current < start {
                return Ok(true);
            }
            let visible = current - self.times.preroll;
            if visible >= self.times.starts.len() {
                return Ok(false);
            }
            let end = self
                .times
                .starts
                .get(visible + 1)
                .copied()
                .unwrap_or(self.times.seconds);
            let (w, h) = frame.dimensions();
            ensure!(
                self.orientation.dimensions([w, h]) == self.info.size,
                "视频中途发生分辨率切换"
            );
            // 仅在解码器下一次调用前借用当前平面。跳转前的参考帧不会分配 RGB。
            Ok(emit(end, &frame))
        };
        let opts = DecodeOptions::new().flush_after_decode(Flush::NoFlush);
        for sample in first..=last {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            let frame = self
                .reader
                .read_sample(self.id, sample)?
                .context("视频帧缺失")?;
            if packet.omit(sample, skip_before, &frame) {
                // 此包确定比目标早，且后续图像不能以它为参考。只修正待丢弃的
                // 帧数，目标及之后的显示时间仍完全由原 MP4 表决定。
                index += 1;
                continue;
            }
            if let Some(frame) = decoder.decode_with_options(packet.pack(&frame)?, opts.clone())?
                && !present(frame, &mut index)?
            {
                return Ok(());
            }
        }
        for frame in decoder.flush_remaining()? {
            if !present(frame, &mut index)? {
                break;
            }
        }
        Ok(())
    }
}
/// 通用路径也是逐像素对照基准。非整数缩放继续采用 image 的覆盖区域与舍入。
fn original(frame: &DecodedYUV<'_>, output: [usize; 2]) -> ColorImage {
    let (w, h) = frame.dimensions();
    let mut rgb = vec![0; w * h * 3];
    frame.write_rgb8(&mut rgb);
    if output != [w, h] {
        let img = image::RgbImage::from_raw(w as u32, h as u32, rgb).unwrap();
        rgb = image::imageops::thumbnail(&img, output[0] as u32, output[1] as u32).into_raw();
    }
    ColorImage::from_rgb(output, &rgb)
}

fn convert(frame: &DecodedYUV<'_>, output: [usize; 2]) -> ColorImage {
    #[cfg(target_arch = "x86_64")]
    if let Some(img) = reduce::reduce(frame, output) {
        return img;
    }
    original(frame, output)
}

pub fn scaled(info: Info, edge: usize) -> [usize; 2] {
    let factor = (edge as f64 / info.size[0].max(info.size[1]) as f64).min(1.);
    info.size
        .map(|x| ((x as f64 * factor).round() as usize).max(1))
}
pub fn poster(path: &Path) -> Result<(Info, ColorImage, Vec<f64>)> {
    let mut movie = Movie::open(File::open(path)?)?;
    let info = movie.info;
    let size = scaled(info, 640);
    let orientation = movie.orientation;
    let mut poster = None;
    movie.run(0., &AtomicBool::new(false), |_, frame| {
        poster = Some(orientation.preview(frame, size));
        false
    })?;
    Ok((info, poster.context("没有可解码首帧")?, movie.times.starts))
}
/// 按显示顺序扫描单个源文件，不经过实时播放器的丢帧或循环队列。
/// 每次只交出一张等比缩小图，回调返回后即可重用解码器的参考缓冲。
pub(crate) fn scan_avc(
    path: &Path,
    cancel: &AtomicBool,
    mut visit: impl FnMut(&ColorImage),
) -> Result<()> {
    let mut movie = Movie::open(File::open(path)?)?;
    let size = scaled(movie.info, 320);
    let orientation = movie.orientation;
    movie.run(0., cancel, |_, frame| {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        visit(&orientation.preview(frame, size));
        true
    })
}
pub fn stream(
    file: File,
    prefetch: Option<File>,
    repeat: bool,
    start: f64,
    size: [usize; 2],
    cancel: &AtomicBool,
    emit: impl FnMut((f64, ColorImage)) -> bool,
) -> Result<()> {
    parts::stream(
        Movie::open(file)?,
        prefetch,
        repeat,
        start,
        size,
        cancel,
        emit,
    )
}

/// 播放、单帧定位与独立的 OpenH264 参考帧检查分开。把每张新画面实际
/// 使用的解码器一并传给查看器，系统组件不可用时诊断不会误报加速成功。
pub(super) fn play(
    file: File,
    prefetch: Option<File>,
    repeat: bool,
    start: f64,
    size: [usize; 2],
    cancel: &AtomicBool,
    emit: impl FnMut((f64, ColorImage, &'static str)) -> bool,
) -> Result<()> {
    play_movie(
        Movie::open(file)?,
        prefetch,
        repeat,
        start,
        size,
        cancel,
        emit,
    )
}

/// 拖动时从同一个安全同步段顺带取得邻帧。向前最多回看三张，绝不为
/// 缓存前一张图多解一个 GOP。时间表的 anchor 和 rank 都含不可见的预卷。
pub(super) fn scrub_window(
    file: File,
    start: f64,
    index: usize,
    size: [usize; 2],
    capacity: usize,
    cancel: &AtomicBool,
    mut emit: impl FnMut(usize, ColorImage, &'static str) -> bool,
) -> Result<()> {
    let movie = Movie::open(file)?;
    let starts = &movie.times.starts;
    ensure!(
        capacity > 0 && starts.get(index) == Some(&start),
        "拖动期间视频帧表改变"
    );
    let (rank, anchor) = movie.times.seek(starts[index]);
    let back = ((capacity - 1) / 2).min(rank - anchor).min(index);
    let mut next = index - back;
    let stop = (next + capacity).min(starts.len());
    // 文件是播放器的私有只读副本。只保留本次窗口的右端点，避免在界面线程
    // 复制整条长片时间表或让工作线程持有原片直到最后一帧解码结束。
    let first = next;
    let begin = starts[first];
    let ends: Vec<_> = (first..stop)
        .map(|i| starts.get(i + 1).copied().unwrap_or(movie.info.seconds))
        .collect();
    // 不使用连续播放的第二路预读。两个解码器都在重排 B 帧后才交付，
    // 系统路径回退时从尚未交付的画面继续，逐个核对区间右端以防错位。
    play_movie(
        movie,
        None,
        false,
        begin,
        size,
        cancel,
        |(end, image, backend)| {
            if next >= stop || end != ends[next - first] {
                return false;
            }
            let current = next;
            next += 1;
            emit(current, image, backend) && next < stop
        },
    )
}

fn play_movie(
    movie: Movie,
    prefetch: Option<File>,
    repeat: bool,
    start: f64,
    size: [usize; 2],
    cancel: &AtomicBool,
    mut emit: impl FnMut((f64, ColorImage, &'static str)) -> bool,
) -> Result<()> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    let (movie, start) = {
        let mut movie = movie;
        let mut resume = start;
        if system::supported(&movie, size) {
            let result = system::play(
                &mut movie,
                repeat,
                &mut resume,
                size,
                cancel,
                |end, frame| emit((end, frame, "in_process_mf_cpu")),
            );
            match result {
                Ok(()) => return Ok(()),
                Err(error) => {
                    #[cfg(feature = "metrics")]
                    if std::env::var_os("BETTER_CUI_VIDEO_TRACE").is_some() {
                        eprintln!("mf_fallback_at={resume:.6} reason={error}");
                    }
                    #[cfg(not(feature = "metrics"))]
                    let _ = error;
                    // 失败发生在最后一帧之后时，不再重复发送尾帧。
                    if cancel.load(Ordering::Relaxed) || (resume >= movie.info.seconds && !repeat) {
                        return Ok(());
                    }
                    if resume >= movie.info.seconds {
                        resume = 0.;
                    }
                }
            }
        }
        (movie, resume)
    };
    parts::stream(
        movie,
        prefetch,
        repeat,
        start,
        size,
        cancel,
        |(end, image)| emit((end, image, "in_process_openh264")),
    )
}
