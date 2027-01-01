//! 把 MP4 的解码时间、合成偏移和剪辑起点换成同一条播放时间线。
//! 不依赖平均帧率推导任意一帧的位置。只解析常速单段剪辑，其他布局交给兼容路径。
use anyhow::{Context, Result, ensure};
use mp4::Mp4Track;

// 约 9 小时的 30 fps 素材。展开前限制帧数，避免按损坏的 sample_count 分配内存。
const MAX_FRAMES: usize = 1_000_000;

#[derive(Clone, Copy, Debug)]
pub(super) struct Edit {
    pub delay: f64,
    pub skip: f64,
    pub length: Option<f64>,
}
impl Edit {
    pub fn read(track: &Mp4Track, movie_scale: u32) -> Result<Self> {
        ensure!(
            movie_scale > 0 && track.timescale() > 0,
            "无效的 MP4 时间基"
        );
        let mut edit = Self {
            delay: 0.,
            skip: 0.,
            length: None,
        };
        let Some(list) = track.trak.edts.as_ref().and_then(|e| e.elst.as_ref()) else {
            return Ok(edit);
        };
        ensure!(list.version <= 1, "未知剪辑表版本");
        let empty = if list.version == 1 {
            u64::MAX
        } else {
            u32::MAX as u64
        };
        for e in &list.entries {
            ensure!(
                edit.length.is_none() && e.media_rate == 1 && e.media_rate_fraction == 0,
                "多段或变速剪辑需兼容解码器"
            );
            // mp4 0.14 将有符号的 media_time 读成无符号。全 1 表示空编辑，
            // 常见于 AAC 晚于视频开始，不能把它解释为数十亿个待跳过的样本。
            let seconds = e.segment_duration as f64 / movie_scale as f64;
            if e.media_time == empty {
                edit.delay += seconds;
                continue;
            }
            ensure!(
                e.media_time <= empty / 2 && e.segment_duration > 0,
                "异常的媒体剪辑起点或时长"
            );
            edit.skip = e.media_time as f64 / track.timescale() as f64;
            edit.length = Some(seconds);
        }
        ensure!(
            edit.delay <= 86400.
                && edit.skip <= 86400.
                && (edit.length.is_some() || list.entries.is_empty()),
            "无效的媒体剪辑表"
        );
        Ok(edit)
    }
}

pub(super) struct Timeline {
    pub starts: Vec<f64>,
    pub seconds: f64,
    pub variable: bool,
    // 第一张可见帧之前可能还需解码不显示的参考帧。
    pub preroll: usize,
    anchors: Vec<usize>,
    // 最大的显示顺序号减解码顺序号。用于界定可以安全裁掉的定位预卷，
    // 不必在每个解码线程中额外保存整段影片的一百万个包序号。
    presentation_lead: usize,
}
impl Timeline {
    pub fn read(t: &Mp4Track, movie_scale: u32) -> Result<Self> {
        let count = t.sample_count() as usize;
        ensure!((1..=MAX_FRAMES).contains(&count), "空视频或帧索引超过上限");
        let table = &t.trak.mdia.minf.stbl;
        let scale = t.timescale() as f64;
        let edit = Edit::read(t, movie_scale)?;
        ensure!(edit.delay == 0., "带片头空段的视频需兼容解码器");
        let mut stamps = Vec::with_capacity(count);
        let mut ticks = 0i64;
        for e in &table.stts.entries {
            ensure!(
                e.sample_delta > 0 && e.sample_count as usize <= count - stamps.len(),
                "无效的帧时长表"
            );
            for _ in 0..e.sample_count {
                stamps.push((ticks, stamps.len()));
                ticks += i64::from(e.sample_delta);
            }
        }
        ensure!(count == stamps.len(), "帧时长表不完整");
        if let Some(ctts) = &table.ctts {
            ensure!(ctts.version <= 1, "未知合成偏移版本");
            let mut i = 0;
            for e in &ctts.entries {
                let end = i + e.sample_count as usize;
                let slice = stamps.get_mut(i..end).context("合成偏移帧数越界")?;
                let shift = if ctts.version == 0 {
                    i64::from(e.sample_offset as u32)
                } else {
                    i64::from(e.sample_offset)
                };
                for (dts, _) in slice {
                    *dts += shift;
                }
                i = end;
            }
            ensure!(i == count, "合成偏移表不完整");
            // OpenH264 输出已按显示顺序重排。只对时间表排序，传给解码器的包仍按 DTS 读取。
            stamps.sort_unstable();
        }
        let sync = table
            .stss
            .as_ref()
            .map(|stss| stss.entries.as_slice())
            .unwrap_or_default();
        Self::from_stamps(stamps, scale, ticks, edit, sync)
    }

    fn from_stamps(
        stamps: Vec<(i64, usize)>,
        scale: f64,
        ticks: i64,
        edit: Edit,
        sync: &[u32],
    ) -> Result<Self> {
        ensure!(
            !stamps.is_empty() && stamps.windows(2).all(|p| p[0].0 < p[1].0),
            "重复或逆序的显示时间"
        );
        let origin = if edit.length.is_some() {
            (edit.skip * scale).round() as i64
        } else {
            stamps[0].0
        };
        // 只有同步帧之前的所有显示帧都来自更早的包时，才可独立从此处重建。
        // 对开放 GOP 的前导 B 帧保守退回到上一处安全起点。
        let mut anchors = vec![0];
        let mut max_packet = 0;
        let mut presentation_lead = 0;
        for (rank, &(_, packet)) in stamps.iter().enumerate() {
            if packet == rank && max_packet < rank && sync.binary_search(&(rank as u32 + 1)).is_ok()
            {
                anchors.push(rank);
            }
            max_packet = max_packet.max(packet);
            presentation_lead = presentation_lead.max(rank.saturating_sub(packet));
        }
        let preroll = stamps
            .partition_point(|&(ts, _)| ts <= origin)
            .checked_sub(1)
            .context("视频首帧晚于剪辑起点")?;
        let seconds = edit.length.unwrap_or(ticks as f64 / scale);
        ensure!(seconds > 0. && seconds <= 86400., "异常的视频时长");
        let starts: Vec<_> = stamps
            .into_iter()
            .skip(preroll)
            .map(|(ts, _)| (ts - origin).max(0) as f64 / scale)
            .take_while(|&s| s < seconds)
            .collect();
        ensure!(!starts.is_empty(), "视频剪辑没有可见帧");
        let variable = starts
            .windows(2)
            .any(|s| ((s[1] - s[0]) - starts[1]).abs() > 1e-8);
        Ok(Self {
            starts,
            seconds,
            variable,
            preroll,
            anchors,
            presentation_lead,
        })
    }
    /// 只暴露已验证独立性的同步点，禁止调用者直接用容器关键帧切开重排队列。
    pub(super) fn sync_points(&self) -> &[usize] {
        &self.anchors
    }

    /// 仅略过起播之前的非参考包。保留靠近目标的 16 张画面，让 H.264
    /// 解码器在输出第一张可见画面前恢复完整的重排窗口。
    pub(super) fn preroll_limit(&self, start: usize) -> usize {
        self.packets_before(start.saturating_sub(16))
    }

    /// 所有小于此上界的零基包号，其显示序号也严格早于指定帧。
    /// 两者都包含剪辑前的预卷。重排跨度不确定时自动缩小可跳过的范围。
    pub(super) fn packets_before(&self, rank: usize) -> usize {
        rank.saturating_sub(self.presentation_lead)
    }

    /// 返回目标显示帧序号和零起始的解码包序号。每个同步帧的两种序号相同。
    pub fn seek(&self, seconds: f64) -> (usize, usize) {
        let rank = self.preroll
            + self
                .starts
                .partition_point(|&s| s <= seconds + 1e-9)
                .saturating_sub(1);
        let first = self.anchors[self.anchors.partition_point(|&i| i <= rank) - 1];
        (rank, first)
    }
}

#[cfg(test)]
#[test]
fn vfr_trim_and_unsafe_anchors() -> Result<()> {
    // 第 3 个包虽然标记为同步帧，其前导帧依赖后续包，必须回退到开头。
    let edit = Edit {
        delay: 0.,
        skip: 0.15,
        length: Some(0.31),
    };
    let timeline = Timeline::from_stamps(
        vec![(0, 0), (10, 3), (20, 2), (30, 1), (40, 4), (50, 5)],
        100.,
        60,
        edit,
        &[1, 3, 5],
    )?;
    // 第 1 个包直到第 3 个位置才显示，不能按解码顺序直接跳过。
    assert_eq!(timeline.packets_before(3), 1);
    assert_eq!(timeline.packets_before(1), 0);
    assert_eq!(timeline.starts, [0., 0.05, 0.15, 0.25]);
    assert_eq!(timeline.seek(0.), (1, 0));
    assert_eq!(timeline.seek(0.05), (2, 0));
    assert_eq!(timeline.seek(0.25), (4, 4));
    assert!(Timeline::from_stamps(vec![(0, 0), (0, 1)], 100., 20, edit, &[]).is_err());
    Ok(())
}
