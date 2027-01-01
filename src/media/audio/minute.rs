//! 读取 mmaudio_real.py 的长片验收副本，直接消费生产 AAC 队列，不调用声卡或外部解码器。
//! 分段时刻独立取自已核对的时间线，不能使用播放器的帧表或报告重新推算。
use super::track_samples;
use anyhow::{Context, Result, ensure};
use mp4::{Mp4Reader, TrackType};
use rodio::{Decoder, Source};
use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
    sync::mpsc::RecvTimeoutError,
    time::Duration,
};

const RATE: usize = 44_100;
const END: usize = RATE * 60;
const CUTS: [usize; 10] = [0, 6, 12, 20, 28, 35, 42, 47, 52, 60];

/// 交叉核对两个独立时间基。VHS 的 tkhd 时长可能向上取整到下一毫秒，
/// 直接用它推算采样点数会高估片尾。以单段编辑表和实际媒体时长共同限定。
fn audio_end(path: &Path) -> Result<usize> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    let reader = Mp4Reader::read_header(BufReader::new(file), len)?;
    ensure!(reader.tracks().len() == 2);
    let track = |kind| {
        reader
            .tracks()
            .values()
            .find(|t| t.track_type().ok() == Some(kind))
    };
    let video = track(TrackType::Video).context("缺少视频轨")?;
    let audio = track(TrackType::Audio).context("缺少音轨")?;
    let scale = u64::from(reader.timescale());
    ensure!(video.sample_count() == 1500 && video.trak.tkhd.duration == 60 * scale);
    ensure!(scale > 0 && audio.timescale() == RATE as u32);
    let edits = &audio
        .trak
        .edts
        .as_ref()
        .and_then(|e| e.elst.as_ref())
        .context("缺少剪辑表")?
        .entries;
    ensure!(
        edits.len() == 1 && edits[0].media_time == 1024,
        "AAC 首包延迟不符"
    );
    let declared = (edits[0].segment_duration * RATE as u64 + scale / 2) / scale;
    let available = audio
        .trak
        .mdia
        .mdhd
        .duration
        .checked_sub(1024)
        .context("AAC 轨过短")?;
    Ok(usize::try_from(declared.min(available))?)
}

/// 目标按声道帧计。只读取所需窗口时丢弃接收端，完整读取时则等到真正断开，
/// 不能把队列暂时没有数据当成片尾。
fn read(path: &Path, rate: usize, start: f64, limit: Option<usize>) -> Result<Vec<f32>> {
    let rx = track_samples(path, start, rate as u32, 2, 0)?;
    let mut samples = Vec::new();
    loop {
        let bytes = match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(bytes) => bytes,
            Err(RecvTimeoutError::Disconnected) => break,
            Err(e) => return Err(e.into()),
        };
        ensure!(!bytes.is_empty() && bytes.len().is_multiple_of(8));
        for pair in bytes.chunks_exact(8) {
            let x = f32::from_le_bytes(pair[..4].try_into()?);
            let y = f32::from_le_bytes(pair[4..].try_into()?);
            ensure!(x.is_finite() && x == y, "单声道转立体声不符");
            samples.push(x);
            if Some(samples.len()) == limit {
                return Ok(samples);
            }
        }
        ensure!(samples.len() <= 61 * rate, "解码输出超过一分钟测试片上限");
    }
    Ok(samples)
}

/// 用 FLAC 原采样率和绝对输出序号独立插值，不借用受测转换器的相位状态。
fn interpolate(reference: &[f32], rate: usize) -> Vec<f32> {
    let n = (reference.len() * rate + RATE / 2) / RATE;
    (0..n)
        .map(|i| {
            let scaled = i * RATE;
            let left = scaled / rate;
            let u = (scaled % rate) as f32 / rate as f32;
            let right = (left + 1).min(reference.len() - 1);
            reference[left] * (1. - u) + reference[right] * u
        })
        .collect()
}

/// AAC 有感知噪声替代，从中间定位的随机状态可以不同。对比同一时间窗的有符号波形，
/// 绝不在附近搜最匹配的偏移。若整体错位，仍应触发失败。
fn similarity(a: &[f32], b: &[f32]) -> Result<f64> {
    ensure!(a.len() == b.len() && !a.is_empty(), "比较窗口长度不符");
    let (mut xx, mut xy, mut yy) = (0., 0., 0.);
    for (&x, &y) in a.iter().zip(b) {
        let (x, y) = (f64::from(x), f64::from(y));
        xx += x * x;
        yy += y * y;
        xy += x * y;
    }
    ensure!(xx > 0. && yy > 0., "比较窗口静音");
    Ok(xy / (xx * yy).sqrt())
}

/// 防止数秒的正确波形掩盖短暂错位。相邻采样点仅用于证伪零偏移，不移动窗口。
fn aligned(pcm: &[f32], reference: &[f32], at: usize) -> Result<()> {
    let end = at + pcm.len();
    let score = similarity(pcm, &reference[at..end])?;
    let earlier = similarity(pcm, &reference[at - 1..end - 1])?;
    let later = similarity(pcm, &reference[at + 1..end + 1])?;
    ensure!(
        score >= 0.5 && score > earlier && score > later,
        "第 {at} 点局部波形错位，前一采样 {earlier}，原位 {score}，后一采样 {later}"
    );
    Ok(())
}

fn check(path: &Path, flac: &[f32], native_end: usize, rate: usize) -> Result<()> {
    let reference = interpolate(flac, rate);
    let decoded = read(path, rate, 0., None)?;
    let expected = (native_end * rate + RATE / 2) / RATE;
    // 重采样器会排空最后一个插值样本，非整数终点至多相差一帧。
    ensure!(
        decoded.len().abs_diff(expected) <= usize::from(rate != RATE),
        "{rate} Hz 期望 {expected} 帧，解码得到 {} 帧",
        decoded.len()
    );
    let mut straight = 1.0_f64;
    let mut sought = 1.0_f64;
    let mut rejoined = 1.0_f64;
    for pair in CUTS.windows(2) {
        let begin = pair[0] * rate;
        let end = (pair[1] * rate).min(decoded.len()).min(reference.len());
        let score = similarity(&decoded[begin..end], &reference[begin..end])?;
        ensure!(
            score >= 0.5,
            "第 {} 秒连续播放与 FLAC 不符，得分 {score}",
            pair[0]
        );
        straight = straight.min(score);
        if begin > 0 {
            let start = begin - rate / 10;
            aligned(&decoded[start..begin + rate / 10], &reference, start)?;
            if rate == 48_000 {
                // 切点前 5 ms 在输出端恰好 240 帧，在输入端为 220.5 帧。
                // 只在整视频帧 seek 会遗漏重开时的半点相位误差。
                let at = begin - rate / 200;
                let pcm = read(path, rate, at as f64 / rate as f64, Some(rate / 10))?;
                ensure!(pcm.len() == rate / 10);
                aligned(&pcm, &decoded, at)?;
                aligned(&pcm, &reference, at)?;
            }
        }
        // 从切点及其前一帧各重开一次，覆盖跨段接缝。首段只需测起点。
        let before = begin.saturating_sub(rate / 25);
        for at in [begin, before]
            .into_iter()
            .take(if begin == 0 { 1 } else { 2 })
        {
            let pcm = read(path, rate, at as f64 / rate as f64, Some(end - at))?;
            if at > 0 {
                ensure!(pcm.len() >= rate / 10);
                aligned(&pcm[..rate / 10], &decoded, at)?;
                aligned(&pcm[..rate / 10], &reference, at)?;
            }
            let score = similarity(&pcm, &reference[at..end])?;
            let same = similarity(&pcm, &decoded[at..end])?;
            ensure!(
                score >= 0.5 && same >= 0.5,
                "定位到第 {at} 点后波形偏移，参考 {score} 连播 {same}"
            );
            sought = sought.min(score);
            rejoined = rejoined.min(same);
        }
    }
    // 从最后一帧及最后 10 ms 直接定位，检查 VHS 音频提前结束后不会回放编码填充。
    for remaining_ms in [40, 10, 0] {
        let at = (60_000 - remaining_ms) * rate / 1000;
        let tail = read(path, rate, at as f64 / rate as f64, None)?;
        let frames = expected.saturating_sub(at);
        let tolerance = usize::from(rate != RATE && frames > 0);
        ensure!(
            tail.len().abs_diff(frames) <= tolerance,
            "距片尾 {remaining_ms} ms 期望 {frames} 帧，收到 {} 帧",
            tail.len()
        );
        // 末端可能只剩十几毫秒。长度相同的静音、重复末包同样必须失败。
        if frames > 0 {
            let n = tail.len().min(decoded.len() - at).min(reference.len() - at);
            ensure!(
                similarity(&tail[..n], &decoded[at..at + n])? >= 0.5
                    && similarity(&tail[..n], &reference[at..at + n])? >= 0.5,
                "距片尾 {remaining_ms} ms 波形不符"
            );
        }
    }
    println!(
        "minute_native rate={rate} samples={} chunks=9 seeks=17 fractional={} tails=3 min_flac={straight:.5} min_seek={sought:.5} min_rejoin={rejoined:.5}",
        decoded.len(),
        if rate == 48_000 { 8 } else { 0 }
    );
    Ok(())
}

#[test]
#[ignore = "需要已验证的一分钟 MMAudio 合成片和参考音轨"]
fn minute_mmaudio_tracks() -> Result<()> {
    let dir = PathBuf::from(std::env::var_os("BETTER_CUI_MINUTE").context("缺少一分钟测试目录")?);
    let source = Decoder::try_from(File::open(dir.join("reference.flac"))?)?;
    ensure!(source.channels() == 1 && source.sample_rate() == RATE as u32);
    let flac = source.take(END + 1).collect::<Vec<_>>();
    ensure!(flac.len() == END && flac.iter().all(|v| v.is_finite()));
    for name in ["mux.mp4", "vhs.mp4"] {
        let path = dir.join(name);
        let end = audio_end(&path)?;
        // 对照组允许已知的 AAC 截尾。明确启用修复版时，不能再沿用该容差。
        if name == "mux.mp4" || std::env::var("BETTER_CUI_VHS_EXACT").as_deref() == Ok("1") {
            ensure!(end == END, "{name} 的音轨必须持续整分钟");
        } else {
            ensure!(end <= END && END - end < 1024, "VHS 的尾差不符");
        }
        println!(
            "minute_track name={name} source_samples={end} tail_delta={}",
            end as i64 - END as i64
        );
        for rate in [RATE, 48_000] {
            check(&path, &flac, end, rate)?;
        }
    }
    Ok(())
}
