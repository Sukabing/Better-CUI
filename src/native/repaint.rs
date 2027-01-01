//! egui 给窗口的是相对延迟。视频按媒体时钟算出剩余时间后，CPU 光栅化、
//! 合成和提交仍会继续耗时。以请求时刻为准，避免提交后再等一整段相同时间。
use super::*;
use std::sync::Mutex;

/// 仅保存本次绘制中最早到期的请求。相对延迟最短的请求未必最早到期，
/// 因此监听每个请求，不能只依赖 egui 合并过的最小延迟回调。
#[derive(Default)]
pub(super) struct Deadlines(Arc<Mutex<Option<Instant>>>);

impl Deadlines {
    pub(super) fn observe(&self, ctx: &Context) {
        let owner = std::thread::current().id();
        let earliest = self.0.clone();
        ctx.set_repaint_observer(move |info| {
            // 回调在 egui 锁内执行，不访问 Context，也不改变后台线程原有的
            // 即时唤醒路径。零延迟及多轮布局由最终 ViewportOutput 一并处理。
            if info.viewport_id == egui::ViewportId::ROOT
                && !info.delay.is_zero()
                && std::thread::current().id() == owner
                && let Some(t) = Instant::now().checked_add(info.delay)
            {
                first(&mut earliest.lock().unwrap(), t);
            }
        });
    }

    pub(super) fn begin(&self) {
        *self.0.lock().unwrap() = None;
    }

    pub(super) fn finish(&self, now: Instant, delay: Duration) -> Option<Instant> {
        // 即时重绘、非绘制线程发出的延时请求，以及没有下一帧的空闲窗口，
        // 仍遵守 egui 的最终输出。Instant 加法溢出表示无限等待。
        let mut next = now.checked_add(delay);
        if let Some(request) = self.0.lock().unwrap().take() {
            first(&mut next, request);
        }
        next
    }
}

fn first(next: &mut Option<Instant>, t: Instant) {
    if next.is_none_or(|previous| t < previous) {
        *next = Some(t);
    }
}

/// 正常播放的上限由播放器给出。到达片尾时超时变成 0，下一次绘制只验收和退出。
pub(super) fn with_timeout(
    mut wake: Option<Instant>,
    start: Instant,
    seconds: f32,
) -> Option<Instant> {
    first(&mut wake, start + Duration::from_secs_f32(seconds));
    wake
}

#[test]
fn repaint_deadline_includes_cpu_submission() {
    let ctx = Context::default();
    let deadlines = Deadlines::default();
    deadlines.observe(&ctx);
    deadlines.begin();
    ctx.request_repaint_after(Duration::from_millis(20));
    ctx.request_repaint_after(Duration::from_millis(80));
    // 用未来的提交时刻模拟慢帧，不让测试依赖真实睡眠或本机负载。
    let now = Instant::now() + Duration::from_millis(90);
    assert!(deadlines.finish(now, Duration::from_millis(20)).unwrap() < now);
    deadlines.begin();
    assert_eq!(deadlines.finish(now, Duration::MAX), None);
    assert_eq!(deadlines.finish(now, Duration::ZERO), Some(now));
}

#[test]
fn hidden_video_ends_without_more_paint_requests() {
    let now = Instant::now();
    let later = now + Duration::from_secs(1);
    assert_eq!(with_timeout(None, now, 1.), Some(later));
    assert_eq!(with_timeout(Some(later), now, 0.), Some(now));
    assert_eq!(with_timeout(Some(later), now, 12.), Some(later));
}
