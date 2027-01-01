//! 按实际呈现的采样序号记录延迟。界面可在一帧消费多条消息，最后一张
//! 才进入纹理，不能拿已被覆盖的旧帧当作已显示，也不能把空闲等待当成绘制耗时。
use crate::backend::LiveFrame;
use anyhow::{Result, ensure};
use std::time::Instant;

#[derive(Default)]
pub(super) struct Samples {
    latest: Option<[Instant; 3]>,
    rows: Vec<[u64; 4]>,
}

impl Samples {
    pub(super) fn observe(&mut self, frame: &LiveFrame) {
        self.latest = Some([frame.received, frame.decoded, Instant::now()]);
    }

    pub(super) fn submitted(&mut self, end: Instant) {
        if let Some([received, decoded, applied]) = self.latest.take() {
            let us = |start, stop: Instant| stop.duration_since(start).as_micros() as u64;
            self.rows.push([
                us(received, decoded),
                us(decoded, applied),
                us(applied, end),
                us(received, end),
            ]);
        }
    }

    pub(super) fn report(&self, received: usize, shown: usize, on_demand: bool) -> Result<()> {
        ensure!(
            shown == self.rows.len() && received >= shown,
            "预览延迟与提交次数不符"
        );
        if shown == 0 {
            return Ok(());
        }
        let ms = |index: usize, percent: usize| {
            let mut values: Vec<_> = self.rows.iter().map(|r| r[index]).collect();
            values.sort_unstable();
            values[(values.len() * percent).div_ceil(100) - 1] as f64 / 1000.
        };
        println!(
            "preview_latency mode={} shown={shown} skipped={} decode_max_ms={:.3} queue_max_ms={:.3} draw_max_ms={:.3} total_p50_ms={:.3} total_p95_ms={:.3} total_max_ms={:.3}",
            if on_demand { "on_demand" } else { "stress" },
            received - shown,
            ms(0, 100),
            ms(1, 100),
            ms(2, 100),
            ms(3, 50),
            ms(3, 95),
            ms(3, 100)
        );
        Ok(())
    }
}

#[test]
fn last_visible_frame_is_counted_once() {
    use std::time::Duration;
    let mut s = Samples::default();
    let t = Instant::now();
    let at = |ms| t + Duration::from_millis(ms);
    s.latest = Some([t, at(2), at(5)]);
    s.submitted(at(9));
    s.submitted(at(16));
    assert_eq!(s.rows, [[2000, 3000, 4000, 9000]]);
    assert!(s.report(2, 1, true).is_ok());
    assert!(s.report(2, 2, true).is_err());
}
