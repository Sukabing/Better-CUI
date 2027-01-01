//! Windows 默认 WASAPI 渲染流的消费计数。CPAL 0.16.0 的 process_output
//! 每次申请容量减去 GetCurrentPadding 所得的全部可写帧，再整块 ReleaseBuffer。
//! 因而除第一次空队列外，可写帧数恰好等于自前次查询以来腾出的帧数。
//! 该版本的 playback 时间戳只在 callback 上加了本次可写帧的时长，
//! 不能由它推断仍在排队的样本数，也无法推断扬声器的物理延迟。
use std::collections::VecDeque;

pub(super) struct OutputQueue {
    // 一帧对应所有声道同一时刻的样本。1 为媒体，0 为预热或断粮时的填充。
    // 即使音量为零或音源本身静音，媒体帧依然记 1。
    slots: VecDeque<u8>,
    pub(super) pending: u64,
}

impl OutputQueue {
    pub(super) fn new(rate: u32) -> Self {
        // 默认共享模式通常只有几十毫秒。设备线程预留一秒的标记空间，
        // 回调内不扩容。异常的大缓冲按设备异常处理，不在实时线程申请内存。
        let limit = rate.clamp(48_000, 384_000) as usize;
        Self {
            slots: VecDeque::with_capacity(limit),
            pending: 0,
        }
    }

    /// 切换音源不能撤回已提交的设备样本。保留这些槽位的物理长度，但清除
    /// 媒体归属，否则新请求会把旧音轨的尾部计入自己的播放时钟。
    #[cfg(windows)]
    pub(super) fn discard_media(&mut self) {
        let (a, b) = self.slots.as_mut_slices();
        a.fill(0);
        b.fill(0);
        self.pending = 0;
    }

    /// 返回本次腾出的媒体帧数以及是否可以释放流。先移除旧块，再登记新块。
    /// 缺数据时每块尾部的填充帧仍占用设备槽位，不可将它们算在后续媒体头上。
    pub(super) fn advance(
        &mut self,
        writable: usize,
        media: u64,
        eof: bool,
    ) -> Option<(u64, bool)> {
        if writable > self.slots.capacity() || media > writable as u64 {
            return None;
        }
        let released = writable.min(self.slots.len());
        let consumed = self.slots.drain(..released).map(u64::from).sum::<u64>();
        let old = self.slots.len();
        self.slots.resize(old + media as usize, 1);
        self.slots.resize(old + writable, 0);
        self.pending = self.pending - consumed + media;
        Some((consumed, eof && self.pending == 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_write_cannot_end_playback_and_short_tail_must_drain() {
        // 48 kHz，初始缓冲 22 ms，随后每 10 ms 腾出一批。先预热再交付
        // 10 ms 的片尾；此时在它前面还有 12 ms 的预热静音。
        let mut queue = OutputQueue::new(48_000);
        assert_eq!(queue.advance(1056, 0, false), Some((0, false)));
        assert_eq!(queue.advance(480, 480, false), Some((0, false)));
        assert_eq!(queue.advance(480, 0, true), Some((0, false)));
        assert_eq!(queue.advance(480, 0, true), Some((384, false)));
        assert_eq!(queue.pending, 96);
        assert_eq!(queue.advance(480, 0, true), Some((96, true)));
        assert_eq!(queue.pending, 0);

        // 未预热时即使整段不足首块，也不能在第一次写入时交还时钟。
        let mut short = OutputQueue::new(48_000);
        assert_eq!(short.advance(1056, 240, false), Some((0, false)));
        assert_eq!(short.advance(480, 0, true), Some((240, true)));
    }

    #[test]
    fn underrun_gaps_stay_in_order_when_callback_sizes_change() {
        let mut queue = OutputQueue::new(48_000);
        // 数字表示有效样本，点表示暂时缺数据的槽位。
        assert_eq!(queue.advance(8, 3, false), Some((0, false))); // 123.....
        assert_eq!(queue.advance(4, 4, false), Some((3, false))); // ....4567
        assert_eq!(queue.advance(2, 1, false), Some((0, false))); // ..45678.
        assert_eq!(queue.advance(6, 0, false), Some((4, false))); // 8.......
        assert_eq!(queue.advance(8, 8, false), Some((1, false)));
        assert_eq!(queue.advance(8, 0, true), Some((8, true)));
        assert_eq!(queue.advance(8, 0, true), Some((0, true)));
    }

    #[test]
    fn callback_cannot_grow_the_queue_or_report_more_samples_than_slots() {
        let mut queue = OutputQueue::new(48_000);
        let capacity = queue.slots.capacity();
        assert_eq!(queue.advance(8, 8, false), Some((0, false)));
        assert_eq!(queue.advance(capacity + 1, 0, false), None);
        assert_eq!(queue.advance(7, 8, false), None);
        assert_eq!(queue.slots.capacity(), capacity);
        assert_eq!(queue.advance(8, 0, true), Some((8, true)));
    }
}
