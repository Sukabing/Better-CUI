//! 画布压力测试。stress 使用内存合成图，workflows 仅读取指定目录的本地文档。
//! 以相邻两次窗口提交的时间差衡量交互流畅度，包含事件等待、UI、光栅化和显示提交。
pub mod inference;
#[cfg(all(windows, feature = "metrics"))]
mod preview_latency;
pub mod workflows;
use anyhow::{Result, ensure};
use serde_json::{Value as V, json};
use std::time::Instant;

pub fn stress(count: usize, crossings: bool) -> Result<V> {
    synthetic(count, crossings, false)
}

/// 把每个奇数列内实际存在的节点上下翻转。独立处理不满的尾行，保持原图
/// 所有位置、顺序、端口、拓扑及外接矩形。相邻行交叉不足以测量贯穿视口的细线。
pub fn long_crossings(count: usize) -> Result<V> {
    synthetic(count, false, true)
}

fn synthetic(count: usize, crossings: bool, long: bool) -> Result<V> {
    ensure!(
        (2..=5000).contains(&count),
        "压力测试节点数应在 2 至 5000 之间"
    );
    let mut nodes = Vec::with_capacity(count);
    let mut links = Vec::with_capacity(count);
    let columns = ((count as f32 * 0.85).sqrt().ceil() as usize).max(2);
    // 每行从独立的 EmptyImage 开始，后续节点用 ImageScaleBy 接力，末尾预览。
    for i in 0..count {
        let id = i + 1;
        let x = i % columns;
        let row = i / columns;
        // 按列两两交换相邻行，只改变节点位置。跨行斜线与水平链的拓扑完全相同，
        // 尾行未填满时不把单独节点移出原有的外接矩形。
        let y = if long && x % 2 == 1 {
            (count - 1 - x) / columns - row
        } else if crossings && x % 2 == 1 && (row ^ 1) * columns + x < count {
            row ^ 1
        } else {
            row
        };
        let first = x == 0;
        let last = x + 1 == columns || id == count;
        let mut inputs = vec![];
        if !first {
            links.push(json!([i, i, 0, id, 0, "IMAGE"]));
            inputs.push(json!({"name":if last{"images"}else{"image"},"type":"IMAGE","link":i}));
        }
        let outputs = if last {
            json!([])
        } else {
            json!([{"name":"IMAGE","type":"IMAGE","links":[id]}])
        };
        let (class, values) = if first {
            ("EmptyImage", json!([256, 256, 1, 3028542]))
        } else if last {
            ("PreviewImage", json!([]))
        } else {
            ("ImageScaleBy", json!(["bilinear", 1.0]))
        };
        nodes.push(json!({"id":id,"type":class,"pos":[x*320,y*220],"size":[244,142],"flags":{},"mode":0,"order":i,"inputs":inputs,"outputs":outputs,"widgets_values":values}));
    }
    Ok(
        json!({"version":0.4,"nodes":nodes,"links":links,"last_node_id":count,"last_link_id":count,"groups":[]}),
    )
}

/// 前六项的顺序与历史巡检日志一致。后续细分含重叠区间，不参与总耗时求和。
#[cfg(feature = "metrics")]
const STAGE_COUNT: usize = 10;
#[cfg(not(feature = "metrics"))]
const STAGE_COUNT: usize = 9;
/// 合计同一 UI 线程内各多行预览的排版耗时，不保存任何正文、字形或节点标识。
/// 局部作用域互不嵌套，笔记还包括链接位置和滚动范围计算。
#[cfg(feature = "metrics")]
pub mod text_time {
    use std::{
        cell::Cell,
        time::{Duration, Instant},
    };
    thread_local! { static TOTAL: Cell<Duration> = const { Cell::new(Duration::ZERO) }; }
    pub fn take() -> Duration {
        TOTAL.replace(Duration::ZERO)
    }
    pub struct Span(Instant);
    pub fn start() -> Span {
        Span(Instant::now())
    }
    impl Drop for Span {
        fn drop(&mut self) {
            TOTAL.set(TOTAL.get() + self.0.elapsed());
        }
    }
}

/// 仅在显式巡检和测试中创建，普通交互不收集分段耗时。
pub struct FrameTimer {
    last: Instant,
    submit_at: Option<Instant>,
    us: [u64; STAGE_COUNT],
}
impl FrameTimer {
    pub fn start() -> Self {
        Self {
            last: Instant::now(),
            submit_at: None,
            us: [0; STAGE_COUNT],
        }
    }
    /// 窗口缓冲的等待先于 UI 计时，不挤进界面构造时间。
    pub fn acquired(start: Instant) -> Self {
        let mut timer = Self::start();
        timer.us[6] = (timer.last - start).as_micros() as u64;
        timer
    }
    /// 只包围 softbuffer 的 present 调用，排除平台事件和显存查询。
    pub fn submitted(&mut self, start: Instant, end: Instant) {
        self.us[7] = end.duration_since(start).as_micros() as u64;
        self.submit_at = Some(end);
    }
    /// 只在实际执行进程显存查询的诊断版输出。子进程独立采样不在该区间。
    #[cfg(all(windows, feature = "metrics"))]
    pub fn queried(&mut self, start: Instant) {
        self.us[8] = start.elapsed().as_micros() as u64;
    }
    /// 无窗口轨迹只记录 CPU 工作，不把没有发生的系统提交作为零耗时样本。
    #[cfg(all(test, feature = "metrics"))]
    pub fn cpu_stages(&self) -> [u64; 4] {
        [self.us[0], self.us[1], self.us[2], self.us[3]]
    }
    pub fn mark(&mut self, stage: usize) {
        let now = Instant::now();
        #[cfg(feature = "metrics")]
        if stage == 0 {
            self.us[9] = text_time::take().as_micros() as u64;
        }
        self.us[stage] = (now - self.last).as_micros() as u64;
        self.last = now;
    }
}

#[derive(Default)]
pub struct Timing {
    last: Option<Instant>,
    // 旧的日志还包含提交后的回读、显存采样。额外保留真实 present 返回的
    // 时刻，才能看清这些诊断开销落在前一帧末尾还是影响下一帧。
    last_submit: Option<Instant>,
    submit_gaps: Vec<u64>,
    stages: Vec<[u64; STAGE_COUNT]>,
    samples: Vec<u64>,
    kept: usize,
    partial: usize,
    refreshed: u64,
    total_rows: u64,
}
impl Timing {
    /// 按实际窗口高度累计行数，允许在测试期间调整窗口尺寸。
    pub fn rows(&mut self, refreshed: usize, height: usize) {
        self.kept += usize::from(refreshed == 0);
        self.partial += usize::from(refreshed > 0 && refreshed < height);
        self.refreshed += refreshed as u64;
        self.total_rows += height as u64;
    }
    /// 各阶段在同一帧内计时。另算相邻提交的间隔，保留事件循环和系统调度的影响。
    pub fn presented(&mut self, mut frame: FrameTimer) {
        if let Some(current) = frame.submit_at
            && let Some(previous) = self.last_submit.replace(current)
        {
            self.submit_gaps
                .push(current.duration_since(previous).as_micros() as u64);
        }
        frame.mark(4);
        self.stages.push(frame.us);
        let now = Instant::now();
        if let Some(last) = self.last.replace(now) {
            self.samples.push((now - last).as_micros() as u64);
        }
    }
    /// 只在回读探针提交后、排序前读取。让诊断分组沿用主报告的同一对时间戳，
    /// 避免额外计时把恰好超过 16.67 毫秒的帧分到另一侧。
    #[cfg(all(windows, feature = "metrics"))]
    pub fn last_interval_us(&self) -> Option<u64> {
        self.samples.last().copied()
    }
    /// 首帧没有前一次提交。必须在分别排序前配对，否则会把不同帧的峰值误判为同一停顿。
    #[cfg(feature = "metrics")]
    fn report_tail(&self) {
        let mut pairs: Vec<_> = self
            .samples
            .iter()
            .zip(self.stages.iter().skip(1))
            .collect();
        pairs.sort_unstable_by_key(|(gap, _)| **gap);
        let tail = &pairs[pairs.len() * 99 / 100..];
        let mean = |i: usize| {
            tail.iter().map(|(_, s)| s[i]).sum::<u64>() as f64 / tail.len() as f64 / 1000.
        };
        let gap = tail.iter().map(|(g, _)| **g).sum::<u64>() as f64 / tail.len() as f64 / 1000.;
        let outside = gap - mean(6) - (0..=4).map(mean).sum::<f64>();
        println!(
            "slowest_1pct_mean_ms n={} gap={gap:.3} ui={:.3} multiline={:.3} tessellate={:.3} raster={:.3} acquire={:.3} present={:.3} submit={:.3} query={:.3} outside={outside:.3}",
            tail.len(),
            mean(0),
            mean(9),
            mean(1),
            mean(2),
            mean(6),
            mean(4),
            mean(7),
            mean(8)
        );
        // 大图偶发停顿会被百分位和分组平均淹没。取同一帧的阶段值，并附上
        // 从首次提交到这次提交的时间。显存查询及系统提交均已计入 present。
        // 最多输出三条，不记录参数、标题、源文件名或任何画面内容。
        let mut worst = self
            .samples
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, gap)| *gap > 16_670)
            .collect::<Vec<_>>();
        worst.sort_unstable_by_key(|(_, gap)| std::cmp::Reverse(*gap));
        for (index, gap) in worst.into_iter().take(3) {
            let stage = &self.stages[index + 1];
            let ms = |i: usize| stage[i] as f64 / 1000.;
            let outside = gap.saturating_sub(stage[6] + stage[..5].iter().sum::<u64>());
            println!(
                "slow_frame index={} elapsed_ms={:.2} gap_ms={:.3} ui={:.3} tessellate={:.3} raster={:.3} acquire={:.3} present={:.3} submit={:.3} query={:.3} outside={:.3}",
                index + 2,
                self.samples[..=index].iter().sum::<u64>() as f64 / 1000.,
                gap as f64 / 1000.,
                ms(0),
                ms(1),
                ms(2),
                ms(6),
                ms(4),
                ms(7),
                ms(8),
                outside as f64 / 1000.
            );
        }
        let mut text: Vec<_> = self.stages.iter().map(|s| s[9]).collect();
        text.sort_unstable();
        let pct = |p: usize| text[(text.len() * p).div_ceil(100) - 1] as f64 / 1000.;
        println!(
            "multiline_ms p50={:.3} p95={:.3} p99={:.3}",
            pct(50),
            pct(95),
            pct(99)
        );
    }
    pub fn report(&mut self, seconds: f32, width: u32, height: u32) -> Result<()> {
        ensure!(!self.samples.is_empty(), "采样不足");
        if !self.submit_gaps.is_empty() {
            self.submit_gaps.sort_unstable();
            let n = self.submit_gaps.len();
            let pct = |p: usize| self.submit_gaps[(n * p).div_ceil(100) - 1] as f64 / 1000.;
            println!(
                "submit_intervals={n} over_16_67_ms={} p50_ms={:.3} p95_ms={:.3} max_ms={:.3}",
                self.submit_gaps.iter().filter(|&&us| us > 16_670).count(),
                pct(50),
                pct(95),
                pct(100)
            );
        }
        println!(
            "retained={} partial={} rows_drawn={} total_rows={}",
            self.kept, self.partial, self.refreshed, self.total_rows
        );
        // p95 看不到一次性的长停顿。各项是独立峰值，不可相加，
        // 也不能将窗口的提交频率当成视频帧率。
        let peak = |i: usize| self.stages.iter().map(|s| s[i]).max().unwrap_or(0) as f64 / 1000.;
        println!(
            "window_max_ms={:.2} over_16_67_ms={} raster_max_ms={:.2} acquire_max_ms={:.2} submit_max_ms={:.2}",
            *self.samples.iter().max().unwrap() as f64 / 1000.,
            self.samples.iter().filter(|&&us| us > 16_670).count(),
            peak(2),
            peak(6),
            peak(7)
        );
        #[cfg(feature = "metrics")]
        self.report_tail();
        self.samples.sort_unstable();
        let n = self.samples.len();
        for (i, name) in [
            "ui",
            "tessellate",
            "raster",
            "composite",
            "present",
            // 保留旧报表字段。窗口合成和打包现已计入并行 raster，不再单独计时。
            "pack_after_blit",
            "buffer_acquire",
            "submit",
            #[cfg(all(windows, feature = "metrics"))]
            "gpu_query",
        ]
        .iter()
        .enumerate()
        {
            // 将窗口细分放在独立一行，保留已有报表读取的六项格式。
            if i == 6 {
                println!("ms (p50/p95)");
            }
            self.stages.sort_unstable_by_key(|s| s[i]);
            let ms = |pct: usize| {
                self.stages[(self.stages.len() * pct).div_ceil(100) - 1][i] as f64 / 1000.
            };
            print!("{name}={:.2}/{:.2} ", ms(50usize), ms(95));
        }
        println!("ms (p50/p95)");
        let pct = |p: usize| self.samples[(n * p).div_ceil(100) - 1] as f64 / 1000.;
        println!(
            "probe: {} frames in {seconds:.2}s size={width}x{height} fps={:.1} p50_ms={:.2} p95_ms={:.2} p99_ms={:.2}",
            n + 1,
            (n + 1) as f32 / seconds,
            pct(50),
            pct(95),
            pct(99)
        );
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{list, parse};
    #[test]
    fn crossed_fixture_only_moves_nodes() {
        let a = stress(1000, false).unwrap();
        let b = stress(1000, true).unwrap();
        assert_eq!(a["links"], b["links"]);
        let positions = |g: &V| {
            list(&g["nodes"])
                .iter()
                .map(|n| n["pos"].to_string())
                .collect::<std::collections::HashSet<_>>()
        };
        assert_eq!(positions(&a), positions(&b));
        let crossed = list(&b["links"])
            .iter()
            .filter(|l| {
                let y = |v: &V| &b["nodes"][v.as_u64().unwrap() as usize - 1]["pos"][1];
                y(&l[1]) != y(&l[3])
            })
            .count();
        assert!(crossed > 900);
    }
    #[test]
    fn long_crossings_keep_positions_and_ports() -> Result<()> {
        for count in [2, 3, 18, 1000, 5000] {
            let mut plain = stress(count, false)?;
            let mut crossed = long_crossings(count)?;
            let mut spans = 0;
            for link in list(&crossed["links"]) {
                let y = |j: usize| {
                    crossed["nodes"][link[j].as_u64().unwrap() as usize - 1]["pos"][1]
                        .as_i64()
                        .unwrap()
                };
                spans += usize::from((y(1) - y(3)).abs() >= 2200);
            }
            if count == 1000 {
                assert!(spans > 660);
            }
            // 取走坐标后比较完整对象，防止顺序、接线或任意保存字段悄悄改变。
            let take = |doc: &mut V| {
                let mut coords: Vec<_> = doc["nodes"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .map(|n| n["pos"].take().to_string())
                    .collect();
                coords.sort_unstable();
                coords
            };
            assert_eq!(take(&mut plain), take(&mut crossed));
            assert!(plain == crossed);
        }
        assert!(long_crossings(usize::MAX).is_err());
        Ok(())
    }

    #[test]
    fn stress_links_stay_in_sync() {
        let g = parse(&stress(1000, false).unwrap().to_string()).unwrap();
        assert_eq!(list(&g["nodes"]).len(), 1000);
        for l in list(&g["links"]) {
            let i = l[1].as_u64().unwrap() as usize;
            assert_eq!(g["nodes"][i - 1]["outputs"][0]["links"][0], l[0]);
            assert_eq!(g["nodes"][i]["inputs"][0]["link"], l[0]);
        }
        assert!(stress(usize::MAX, false).is_err());
    }
}
