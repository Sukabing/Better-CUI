//! Windows 播放中切轨、调速或跳转时，保留同一端点的共享流。
//! 旧请求只能交给设备已缓冲的尾部。每份新音源有独立的 PCM、读指针和消费时钟。
use super::*;
use std::sync::Mutex;

#[derive(Default)]
struct Slot {
    next: Option<Feed>,
    // 接收端释放会销毁缓存并唤醒旧解码器，由设备线程定时回收，避免在实时回调做析构。
    retired: Option<Feed>,
}

#[derive(Clone, Default)]
pub(super) struct Handoff(Arc<Mutex<Slot>>);

impl Handoff {
    fn publish(&self, next: Feed) {
        let mut slot = self.0.lock().unwrap();
        let old = std::mem::replace(
            &mut *slot,
            Slot {
                next: Some(next),
                retired: None,
            },
        );
        drop(slot);
        drop(old);
    }

    pub fn collect(&self) {
        let old = self.0.lock().unwrap().retired.take();
        drop(old);
    }

    /// 只有已取消的请求需要检查交接。设备线程正好占用槽位时本次回调静音，
    /// 下次再试，绝不等待。每次发布都腾空 retired，交换本身不分配内存。
    pub fn adopt(&self, active: &mut Feed, queue: &mut output_queue::OutputQueue) {
        if !active.state.cancelled.load(Ordering::Acquire) {
            return;
        }
        if let Ok(mut slot) = self.0.try_lock()
            && let Some(next) = slot.next.take()
        {
            slot.retired = Some(std::mem::replace(active, next));
            queue.discard_media();
        }
    }
}

impl Output {
    /// 仅在之前的播放器明确请求连续换源时短暂等待下一项。旧解码器的管道、
    /// 不同端点或格式、驱动故障一律退回先释放再重开，不让两个流同时输出。
    pub fn follow(self, mut request: Request, incoming: &Receiver<Request>) -> Option<Request> {
        loop {
            match request.wait_for_output(&self) {
                OutputEnd::Changed => {
                    drop(self);
                    request.state.reroute.store(true, Ordering::Release);
                    return None;
                }
                OutputEnd::Expired => return None,
                OutputEnd::Released => {}
            }
            if !request.state.replace.load(Ordering::Acquire)
                || request.state.failed.load(Ordering::Acquire)
                || self._pipe.is_some()
            {
                return None;
            }
            // 连续调速时，队列中间的请求可能在准备完成前就被替换。统一截止，
            // 不能每跳过一个过期请求都把释放设备的等待时间再延长一轮。
            let until = std::time::Instant::now() + Duration::from_millis(80);
            loop {
                let remaining = until.checked_duration_since(std::time::Instant::now())?;
                let next = incoming.recv_timeout(remaining).ok()?;
                if !Arc::ptr_eq(&request.source, &next.source) {
                    return Some(next);
                }
                if self.attach(&next) {
                    request = next;
                    break;
                }
                if !(next.state.cancelled.load(Ordering::Acquire)
                    && next.state.replace.load(Ordering::Acquire))
                {
                    return Some(next);
                }
            }
        }
    }

    fn attach(&self, next: &Request) -> bool {
        if next.state.cancelled.load(Ordering::Acquire)
            || self.driver.driver_error.load(Ordering::Acquire)
            || next.codec == Codec::Ffmpeg
        {
            return false;
        }
        let Some(device) = next.output() else {
            return false;
        };
        if !same_endpoint(&self.device, &device) {
            return false;
        }
        let Ok(config) = device.default_output_config() else {
            return false;
        };
        if self.format != config.sample_format()
            || self.config != config.config()
            || next.state.cancelled.load(Ordering::Acquire)
        {
            return false;
        }
        let rate = self.config.sample_rate.0;
        let channels = self.config.channels;
        let Ok(rx) = track_samples(&next.source.path, next.start, rate, channels, next.track)
        else {
            return false;
        };
        if next.state.cancelled.load(Ordering::Acquire)
            || self.driver.driver_error.load(Ordering::Acquire)
        {
            return false;
        }
        let rx = next.speed.stream(rx, rate, channels);
        next.state.rate.store(rate, Ordering::Release);
        self.slot.publish(Feed::new(rx, next.state.clone()));
        #[cfg(all(test, feature = "metrics"))]
        if let Some(audit) = &next.state.audit {
            audit.reused();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(sample: f32) -> Feed {
        let (tx, rx) = mpsc::channel();
        tx.send(sample.to_le_bytes().repeat(8)).unwrap();
        let state = Arc::new(State::default());
        state.volume.store(100, Ordering::Relaxed);
        state.started.store(true, Ordering::Release);
        Feed::new(rx, state)
    }

    #[test]
    fn cancelled_first_callback_still_fills_the_device() {
        let mut q = output_queue::OutputQueue::new(48000);
        let slot = Handoff::default();
        let mut current = feed(0.75);
        let driver = current.state.clone();
        driver.cancelled.store(true, Ordering::Release);
        let mut first = [1_f32; 1056];
        current.write_callback(&mut first, 1, None, &mut q, &driver);
        assert_eq!(first, [0.; 1056]);
        slot.publish(feed(-0.25));
        slot.adopt(&mut current, &mut q);
        // 新轨只有 8 帧。写入它们的当轮已腾出 480 帧，下一轮还剩 96 帧前导
        // 静音。第三轮连同这 96 帧一起消费新轨，随后计数保持在 8。
        for (i, consumed) in [0, 0, 8, 8].into_iter().enumerate() {
            let mut buf = [1_f32; 480];
            current.write_callback(&mut buf, 1, None, &mut q, &driver);
            assert_eq!(buf[..8], [if i == 0 { -0.25 } else { 0. }; 8]);
            assert_eq!(buf[8..], [0.; 472]);
            assert_eq!(current.state.clock.load(Ordering::Acquire), consumed);
            assert_eq!(driver.clock.load(Ordering::Acquire), 0);
        }
    }

    #[test]
    fn replacement_drops_partial_pcm_and_preserves_device_padding() {
        let slot = Handoff::default();
        let mut q = output_queue::OutputQueue::new(48000);
        let mut current = feed(0.75);
        let mut buf = [0_f32; 4];
        current
            .playback
            .render(&mut buf, &current.rx, 1, &current.state);
        assert_eq!(buf, [0.75; 4]);
        assert_eq!(q.advance(4, 4, false), Some((0, false)));
        current.state.cancelled.store(true, Ordering::Release);
        slot.publish(feed(-0.25));
        // 未被接收的中间一次选择可以直接覆盖，读指针不能沿用旧 PCM。
        let next = feed(0.125);
        next.state.started.store(false, Ordering::Release);
        slot.publish(next);
        let guard = slot.0.lock().unwrap();
        slot.adopt(&mut current, &mut q);
        assert!(current.state.cancelled.load(Ordering::Acquire));
        drop(guard);
        slot.adopt(&mut current, &mut q);
        slot.collect();
        assert_eq!(q.pending, 0);
        assert_eq!(
            current
                .playback
                .render(&mut buf, &current.rx, 1, &current.state),
            (0, false)
        );
        assert_eq!(buf, [0.; 4]);
        current.state.started.store(true, Ordering::Release);
        current
            .playback
            .render(&mut buf, &current.rx, 1, &current.state);
        assert_eq!(buf, [0.125; 4]);
        assert_eq!(q.advance(2, 2, false), Some((0, false)));
        assert_eq!(q.advance(2, 2, false), Some((0, false)));
        assert_eq!(q.advance(2, 0, true), Some((2, false)));
        assert_eq!(q.advance(2, 0, true), Some((2, true)));
    }
}
