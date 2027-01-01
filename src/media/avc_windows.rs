//! 长 GOP 的 4K 视频在同一同步段内并行软件解码。短片和低分辨率素材
//! 沿用原解码器，避免初始化开销。所有时间仍由 MP4 的显示顺序表确定。
use super::*;
use std::collections::BTreeSet;
#[path = "avc_mf.rs"]
mod mf;

pub(super) fn supported(movie: &Movie, size: [usize; 2]) -> bool {
    let [w, h] = movie.orientation.dimensions(movie.info.size);
    let [ow, oh] = movie.orientation.dimensions(size);
    // 查看器、编辑器、导演和悬停使用同一套 I420 缩放。
    // 非整倍数保持原解码路径，不能先缩到近似分辨率再做二次插值。
    let keys = movie.times.sync_points();
    movie.info.large_avc()
        && w.is_multiple_of(32)
        && h.is_multiple_of(16)
        && [2, 3, 6, 8]
            .into_iter()
            .any(|factor| w == ow * factor && h == oh * factor)
        && is_x86_feature_detected!("avx2")
        && keys
            .iter()
            .copied()
            .zip(keys.iter().copied().skip(1).chain([movie.count as usize]))
            .any(|(first, end)| end - first > 48)
        && std::env::var_os("BETTER_CUI_OPENH264_ONLY").as_deref()
            != Some(std::ffi::OsStr::new("1"))
}

pub(super) fn play(
    movie: &mut Movie,
    repeat: bool,
    resume: &mut f64,
    size: [usize; 2],
    cancel: &AtomicBool,
    mut emit: impl FnMut(f64, ColorImage) -> bool,
) -> Result<()> {
    let [w, h] = movie.orientation.dimensions(movie.info.size);
    let output = movie.orientation.dimensions(size);
    let track = &movie.reader.tracks()[&movie.id];
    let scale = i128::from(track.timescale());
    ensure!(scale > 0, "缺少视频时间基");
    // 先用宽整数换算，避免长片的时间戳乘 10^7 后溢出。
    let ticks = |n: i128| -> Result<i64> { Ok(i64::try_from(n * 10_000_000 / scale)?) };
    while !cancel.load(Ordering::Relaxed) {
        let (start, anchor) = movie.times.seek(*resume);
        let mut rank = anchor;
        let mut packet = AnnexB::new(&movie.reader.tracks()[&movie.id])?;
        let mut decoder = mf::Software::open([w, h], movie.info.fps)?;
        let mut pending = BTreeSet::new();
        let mut last = None;
        // 解码器可以重排 B 帧，但不能跳过任何已提交的时间戳。每次只保留
        // 尚未交付的短队列，发现丢帧或不支持的布局时从第一张未交付画面回退。
        #[cfg(feature = "metrics")]
        let mut trace = std::env::var_os("BETTER_CUI_VIDEO_TRACE")
            .map(|_| (Instant::now(), Duration::ZERO, Duration::ZERO, 0usize));
        let mut closed = false;
        for index in anchor as u32 + 1..=movie.count + 1 {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            let input = if index <= movie.count {
                let sample = movie
                    .reader
                    .read_sample(movie.id, index)?
                    .context("视频帧缺失")?;
                let pts =
                    ticks(i128::from(sample.start_time) + i128::from(sample.rendering_offset))?;
                let duration = ticks(sample.duration.into())?;
                ensure!(
                    duration > 0 && pending.len() < 128 && pending.insert(pts),
                    "时间戳无法区分"
                );
                Some((packet.pack(&sample)?, pts, duration))
            } else {
                None
            };
            let more = decoder.feed(input, |pts, bytes| {
                if cancel.load(Ordering::Relaxed) {
                    closed = true;
                    return Ok(false);
                }
                ensure!(
                    pending.pop_first() == Some(pts) && last.is_none_or(|prev| prev < pts),
                    "解码器改变了显示顺序"
                );
                last = Some(pts);
                let current = rank;
                rank += 1;
                if current < start {
                    return Ok(true);
                }
                let visible = current - movie.times.preroll;
                let end = movie
                    .times
                    .starts
                    .get(visible + 1)
                    .copied()
                    .unwrap_or(movie.info.seconds);
                #[cfg(feature = "metrics")]
                let convert = Instant::now();
                let (y, uv) = bytes.split_at(w * h);
                let (u, v) = uv.split_at(w * h / 4);
                let image = reduce::planar([w, h], [y, u, v], [w, w / 2, w / 2], output)
                    .context("不支持当前缩放比例")?;
                let image = movie.orientation.arrange(image);
                #[cfg(feature = "metrics")]
                if let Some((before, decode, scale, count)) = &mut trace {
                    *decode += convert.duration_since(*before);
                    *scale += convert.elapsed();
                    *count += 1;
                }
                *resume = end;
                closed = !emit(end, image);
                #[cfg(feature = "metrics")]
                if let Some((before, ..)) = &mut trace {
                    *before = Instant::now();
                }
                Ok(!closed && visible + 1 < movie.times.starts.len())
            })?;
            if !more {
                break;
            }
        }
        #[cfg(feature = "metrics")]
        if let Some((_, decode, scale, count)) = trace {
            println!(
                "mf_cpu_frames={count} feed_ms={:.2} convert_ms={:.2}",
                decode.as_secs_f64() * 1000.,
                scale.as_secs_f64() * 1000.
            );
        }
        if closed || cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        ensure!(
            rank >= movie.times.preroll + movie.times.starts.len(),
            "系统解码未到片尾"
        );
        if !repeat {
            return Ok(());
        }
        *resume = 0.;
    }
    Ok(())
}
