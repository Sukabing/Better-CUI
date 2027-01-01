//! MP4 视频的 AAC-LC 音轨。按容器剪辑表补齐前导静音并跳过编码延迟。
//! 直接读音频包，避免按视频关键帧定位音频；采样率转换统一在剪辑之后进行。
use super::timeline::Edit;
use anyhow::{Context, Result, ensure};
use mp4::{AudioObjectType, ChannelConfig, Mp4Reader};
use std::{fs::File, io::BufReader, path::Path};
use symphonia_codec_aac::AacDecoder;
use symphonia_core::{
    audio::{Layout, SampleBuffer},
    codecs::{CODEC_TYPE_AAC, CodecParameters, Decoder},
    formats::Packet,
};

pub(super) struct Aac {
    reader: Mp4Reader<BufReader<File>>,
    id: u32,
    next: u32,
    count: u32,
    decoder: AacDecoder,
    pub rate: u32,
    pub channels: u16,
    // 下述计数在原始音轨上计算，单位为每声道帧，不按交错样本数计算。
    skip: u64,
    end: u64,
    silence: u64,
    // 保存一个变换块，按范围读出有效部分，无需为剪辑区间再复制一次 PCM。
    pcm: Option<SampleBuffer<f32>>,
    range: std::ops::Range<usize>,
}
/// 从两个采样网格最近的公共起点解码，在重采样后丢弃余数帧。
/// 例如 44.1 → 48 kHz 时每 147 个源帧对齐 160 个目标帧。直接四舍五入到
/// 源帧会在 5 ms 处引入半个源帧的误差，后续整段波形都会偏移。
fn phase(start: f64, input: u32, output: u32) -> (u64, usize) {
    let (mut a, mut b) = (input, output);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let period = u64::from(output / a);
    let at = (start * f64::from(output)).round() as u64;
    (
        (at / period).saturating_mul(u64::from(input / a)),
        (at % period) as usize,
    )
}

#[test]
fn phase_keeps_the_absolute_output_sample() {
    assert_eq!(phase(5.995, 44100, 48000), (1798 * 147, 80));
    for (input, output) in [
        (44100, 48000),
        (48000, 44100),
        (44100, 44100),
        (32000, 96000),
    ] {
        for i in 0..10000_u64 {
            let (base, skip) = phase(i as f64 / f64::from(output), input, output);
            assert_eq!(
                base * u64::from(output),
                (i - skip as u64) * u64::from(input)
            );
        }
    }
}

impl Aac {
    pub fn open(path: &Path, start: f64, index: usize, output_rate: u32) -> Result<(Self, usize)> {
        ensure!(
            output_rate > 0 && start.is_finite() && (0.0..=86401.).contains(&start),
            "无效音频位置或输出采样率"
        );
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        let reader = Mp4Reader::read_header(BufReader::new(file), len)?;
        // 与视频探测和 FFmpeg 的 0:a:N 使用相同的容器顺序。轨道 ID 可不连续，
        // tracks() 是哈希表，直接遍历会让两条声音在重新打开文件时互换。
        let t = super::tracks::mp4_audio(&reader)
            .nth(index)
            .context("所选音轨不存在")?;
        ensure!(t.trafs.is_empty(), "分片音频需兼容解码器");
        ensure!(
            t.audio_profile()? == AudioObjectType::AacLowComplexity,
            "需要 AAC-LC 音轨"
        );
        let rate = t.sample_freq_index()?.freq();
        ensure!(t.timescale() == rate && rate > 0, "非标准 AAC 时间基");
        let (channels, layout) = match t.channel_config()? {
            ChannelConfig::Mono => (1, Layout::Mono),
            ChannelConfig::Stereo => (2, Layout::Stereo),
            _ => anyhow::bail!("多声道音轨需兼容解码器"),
        };
        let mut params = CodecParameters::new();
        params
            .for_codec(CODEC_TYPE_AAC)
            .with_sample_rate(rate)
            .with_channel_layout(layout);
        let decoder = AacDecoder::try_new(&params, &Default::default())?;
        let edit = Edit::read(t, reader.timescale())?;
        let ticks = |sec: f64| (sec * rate as f64).round() as u64;
        let pad = ticks(edit.delay);
        let trim = ticks(edit.skip);
        let (offset, discard) = phase(start, rate, output_rate);
        let silence = pad.saturating_sub(offset) * u64::from(channels);
        let skip = trim + offset.saturating_sub(pad);
        let mut total = 0u64;
        let mut packets = 0u64;
        let mut anchor = 0;
        let count = t.sample_count();
        for entry in &t.trak.mdia.minf.stbl.stts.entries {
            let delta = u64::from(entry.sample_delta);
            let n = u64::from(entry.sample_count);
            ensure!(
                (1..=1024).contains(&delta)
                    && (delta == 1024 || packets + n == u64::from(count) && n == 1),
                "异常 AAC 包时长"
            );
            if total <= skip {
                anchor = packets + ((skip - total) / delta).min(n);
            }
            total += n * delta;
            packets += n;
        }
        ensure!(
            count > 0 && packets == u64::from(count) && total <= 86401 * u64::from(rate),
            "音频时间表不完整"
        );
        let end = edit.length.map_or(total, |d| (trim + ticks(d)).min(total));
        // AAC 的相邻变换块有重叠。从目标前两个包开始恢复滤波状态，
        // 再定位到首个有效 PCM 样本，不能直接丢弃整个目标包。
        let next = anchor.saturating_sub(2) as u32 + 1;
        Ok((
            Self {
                rate,
                channels,
                decoder,
                id: t.track_id(),
                next,
                count,
                reader,
                skip,
                end,
                silence,
                pcm: None,
                range: 0..0,
            },
            discard,
        ))
    }
    fn packet(&mut self) -> Result<bool> {
        if self.next > self.count || self.skip >= self.end {
            return Ok(false);
        }
        let sample = self
            .reader
            .read_sample(self.id, self.next)?
            .context("音频包缺失")?;
        self.next += 1;
        let ts = sample.start_time;
        let dur = u64::from(sample.duration);
        let packet = Packet::new_from_slice(self.id, ts, dur, &sample.bytes);
        let audio = self.decoder.decode(&packet)?;
        let channels = usize::from(self.channels);
        ensure!(
            audio.spec().rate == self.rate
                && audio.spec().channels.count() == channels
                && audio.frames() >= dur as usize,
            "音频规格发生变化"
        );
        ensure!(audio.frames() <= 1024, "非标准 AAC-LC 块长");
        let buf = self
            .pcm
            .get_or_insert_with(|| SampleBuffer::<f32>::new(1024, *audio.spec()));
        buf.copy_interleaved_ref(audio);
        let lo = self.skip.saturating_sub(ts).min(dur) as usize * channels;
        let hi = self.end.saturating_sub(ts).min(dur) as usize * channels;
        self.range = lo..hi;
        self.skip = self.skip.max(ts + dur);
        Ok(true)
    }
}
impl Iterator for Aac {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.silence > 0 {
            self.silence -= 1;
            return Some(0.);
        }
        loop {
            if let Some(i) = self.range.next() {
                return self.pcm.as_ref()?.samples().get(i).copied();
            }
            // 与原有音频源的 EOF 行为一致，损坏的音轨不能阻止静音画面继续播放。
            if !self.packet().ok()? {
                return None;
            }
        }
    }
}
