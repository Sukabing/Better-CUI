//! 网络回包先进入原有有界队列，再通知窗口。一次唤醒可以排空多条消息，
//! 不为每个进度事件创建一个绘制帧，也不用在工作线程上访问 egui 的窗口锁。
use super::{App, Event};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
    mpsc::SyncSender,
};

/// 部分任务可在原生事件循环创建前启动，因此早先克隆的发送端也必须共享唤醒器。
#[derive(Default)]
struct Wake {
    notify: OnceLock<Box<dyn Fn() + Send + Sync>>,
    pending: AtomicBool,
}

#[derive(Clone)]
pub(super) struct Delivery {
    tx: SyncSender<Event>,
    wake: Arc<Wake>,
}

impl Delivery {
    pub(super) fn new(tx: SyncSender<Event>) -> Self {
        Self {
            tx,
            wake: Arc::default(),
        }
    }

    pub(super) fn send(&self, event: Event) -> Result<(), ()> {
        self.tx.send(event).map_err(|_| ())?;
        if let Some(notify) = self.wake.notify.get()
            && !self.wake.pending.swap(true, Ordering::AcqRel)
        {
            notify();
        }
        Ok(())
    }

    /// 必须在第一次 try_recv 之前复位。如果等读空后才复位，
    /// 在末次读取与复位之间到达的消息可能被错误地归入上一轮。
    pub(super) fn begin_drain(&self) {
        self.wake.pending.store(false, Ordering::Release);
    }
}

impl App {
    pub(crate) fn wake_on_delivery(&self, notify: impl Fn() + Send + Sync + 'static) {
        let _ = self.tx.wake.notify.set(Box::new(notify));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn arrivals_coalesce_and_rearm_before_drain() {
        let (send, recv) = mpsc::sync_channel(4);
        let tx = Delivery::new(send);
        let early = tx.clone();
        let (ping, wake) = mpsc::channel();
        assert!(
            tx.wake
                .notify
                .set(Box::new(move || {
                    ping.send(()).unwrap();
                }))
                .is_ok()
        );
        early.send(Event::Ready).unwrap();
        tx.send(Event::Ready).unwrap();
        assert_eq!(wake.try_iter().count(), 1);
        tx.begin_drain();
        // 模拟处理旧回执期间新帧到达。即便多一次唤醒，也不能遗漏它。
        early.send(Event::Ready).unwrap();
        assert_eq!(wake.try_iter().count(), 1);
        assert_eq!(recv.try_iter().count(), 3);
        tx.begin_drain();
        drop(recv);
        assert!(tx.send(Event::Ready).is_err());
        assert!(wake.try_recv().is_err());
    }
}
