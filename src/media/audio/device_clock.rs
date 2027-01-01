//! 仅在显式启用的 Windows 设备测试中连接默认声卡或第二个输出端点。走真实 AAC、变速和增益路径，
//! 但始终检查并覆写输出为设备格式的静音值。不改变系统音量，不采集麦克风或回放。
use super::*;
use crate::{
    media::{self, Speed},
    metrics::Meter,
};
use anyhow::ensure;
use std::{cell::RefCell, path::PathBuf, thread, time::Instant};

thread_local! {
    // 并行测试不能误接收别的播放器的设备回调。只有创建流的测试线程设置此值。
    static ACTIVE: RefCell<Option<Arc<Audit>>> = const { RefCell::new(None) };
}

pub(super) fn observer() -> Option<Arc<Audit>> {
    ACTIVE.with(|slot| slot.borrow().clone())
}

#[derive(Default)]
pub(super) struct Audit {
    // 测试只记录第一条请求相对界面发起时刻的时间，回调只做一次原子写入。
    begin: std::sync::OnceLock<Instant>,
    marks: [AtomicU64; 10],
    opened: AtomicU32,
    reused: AtomicU32,
    active: AtomicU32,
    change_default: AtomicBool,
    alternate_output: AtomicBool,
    calls: AtomicU64,
    silent_holds: AtomicU64,
    nonzero: AtomicBool,
    pub(super) failed: AtomicBool,
    lead_us: AtomicU64,
    submitted: AtomicU64,
    drained: AtomicU64,
    peak_pending: AtomicU64,
    last_write: AtomicU64,
    last_drain: AtomicU64,
}

// 把“界面不再使用”和“设备确已释放”分开检查。等待只在测试线程发生。
pub(super) struct Guard<'a>(&'a Audit);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::Release);
    }
}

impl Audit {
    pub(super) fn mark(&self, step: usize) {
        let slot = &self.marks[step];
        if slot.load(Ordering::Relaxed) == 0 {
            let us = self.begin.get_or_init(Instant::now).elapsed().as_micros() as u64;
            slot.store(us + 1, Ordering::Relaxed);
        }
    }

    fn stages(&self) -> Result<()> {
        let times = self.marks.each_ref().map(|v| v.load(Ordering::Relaxed));
        ensure!(times.iter().all(|v| *v > 0), "启动事件不完整 {times:?}");
        let [
            request,
            worker,
            device,
            config,
            decode,
            build,
            start,
            callback,
            write,
            drain,
        ] = times.map(|v| (v - 1) as f64 / 1000.);
        println!(
            "audio_start_ms request={request:.2} worker={worker:.2} device={device:.2} config={config:.2} decode={decode:.2} build={build:.2} gate={start:.2} callback={callback:.2} write={write:.2} drain={drain:.2}"
        );
        ensure!(drain >= write && write >= start && write >= callback);
        Ok(())
    }

    pub(super) fn reused(&self) {
        self.reused.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn alternate(&self) -> bool {
        self.alternate_output.load(Ordering::Acquire)
    }

    // 只替换一次端点比较结果。设备释放、音频重开和回调均走真实路径。
    pub(super) fn inject_switch(&self) -> bool {
        self.change_default.swap(false, Ordering::AcqRel)
    }

    pub(super) fn opening(&self) -> Guard<'_> {
        self.opened.fetch_add(1, Ordering::Relaxed);
        assert_eq!(self.active.fetch_add(1, Ordering::AcqRel), 0);
        Guard(self)
    }

    fn released(&self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.active.load(Ordering::Acquire) != 0 {
            ensure!(Instant::now() < deadline, "未回收声卡");
            thread::sleep(Duration::from_millis(2));
        }
        self.verify()
    }

    /// 取消后的静音不属于任何一条音轨，独立记录，避免改变末帧消费序号。
    pub(super) fn cancelled_write<T: SizedSample>(&self, buf: &mut [T]) {
        if buf.iter().any(|&v| v != T::EQUILIBRIUM) {
            self.nonzero.store(true, Ordering::Release);
        }
        buf.fill(T::EQUILIBRIUM);
        self.silent_holds.fetch_add(1, Ordering::Release);
    }

    /// 在 CPAL 回调中不分配内存、不加锁、不打印。即使软件增益出现回归也必须静音交付。
    pub(super) fn check<T: SizedSample>(&self, buf: &mut [T], info: &cpal::OutputCallbackInfo) {
        if buf.iter().any(|&v| v != T::EQUILIBRIUM) {
            self.nonzero.store(true, Ordering::Release);
        }
        buf.fill(T::EQUILIBRIUM);
        let stamp = info.timestamp();
        if let Some(lead) = stamp.playback.duration_since(&stamp.callback) {
            self.lead_us
                .fetch_max(lead.as_micros() as u64, Ordering::Relaxed);
        }
        self.calls.fetch_add(1, Ordering::Relaxed);
    }

    /// 统计真实设备回调序号，确保片尾的最后一批样本至少在下一次回调才被计入。
    /// 切轨与暂停会丢弃在途样本，只有单次、完整播放才能比较两项总数。
    pub(super) fn observe_queue(&self, frames: u64, consumed: u64, pending: u64) {
        let call = self.calls.load(Ordering::Relaxed);
        if frames > 0 {
            self.mark(8);
            self.last_write.store(call, Ordering::Relaxed);
            self.submitted.fetch_add(frames, Ordering::Relaxed);
        }
        if consumed > 0 {
            self.mark(9);
            self.last_drain.store(call, Ordering::Relaxed);
            self.drained.fetch_add(consumed, Ordering::Relaxed);
        }
        self.peak_pending.fetch_max(pending, Ordering::Relaxed);
    }

    fn verify_drained(&self, clock: u64) -> Result<()> {
        let submitted = self.submitted.load(Ordering::Relaxed);
        let drained = self.drained.load(Ordering::Relaxed);
        let peak = self.peak_pending.load(Ordering::Relaxed);
        let write = self.last_write.load(Ordering::Relaxed);
        let drain = self.last_drain.load(Ordering::Relaxed);
        println!(
            "device_queue submitted={submitted} drained={drained} peak_pending={peak} last_write_callback={write} last_drain_callback={drain}"
        );
        ensure!(
            clock == drained && drained == submitted,
            "设备仍有未消费的媒体帧"
        );
        if submitted > 0 {
            ensure!(
                peak > 0 && write > 0 && drain > write,
                "片尾在提交当轮就被计入"
            );
        }
        Ok(())
    }

    fn verify(&self) -> Result<()> {
        ensure!(!self.failed.load(Ordering::Acquire), "CPAL 设备报错");
        ensure!(
            !self.nonzero.load(Ordering::Acquire),
            "零增益产生了非静音输出"
        );
        Ok(())
    }
}

/// 只观察一段连续播放，不跨越定位、暂停或切轨。异步设备线程可能恰好在 update
/// 期间确认新一批已消费帧，所以用前后两次消费计数夹住播放器时钟。
fn advance(
    player: &mut Player,
    ctx: &egui::Context,
    meter: &mut Meter,
    audit: &Audit,
    speed: Speed,
    delta: f64,
) -> Result<()> {
    let origin = player.position();
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut readings = 0;
    let mut previous = origin;
    let mut max_late = 0.0_f64;
    let started = Instant::now();
    let mut max_update = Duration::ZERO;
    let mut opening_ticks = 0;
    loop {
        ensure!(Instant::now() < deadline, "等待音频回调超时");
        ensure!(player.playing && !player.muted && player.volume == 0 && player.speed == speed);
        let before = player.audio.as_ref().map_or(0., |sink| sink.elapsed().0);
        let tick = Instant::now();
        player.update(ctx);
        max_update = max_update.max(tick.elapsed());
        if player.audio.is_some() && player.position() == origin {
            opening_ticks += 1;
        }
        meter.sample()?;
        audit.verify()?;
        ensure!(player.error.is_empty(), "{}", player.error);
        if !player.waiting {
            let sink = player.audio.as_ref().context("设备未启动或提前结束")?;
            let (after, ended) = sink.elapsed();
            ensure!(!ended && sink.state.volume.load(Ordering::Relaxed) == 0);
            let at = player.position();
            ensure!(at >= previous && player.origin == origin);
            let output = (at - origin) / speed.factor();
            ensure!(
                before <= output + 1e-9 && output <= after + 1e-9,
                "媒体时钟未跟随已离开设备缓冲区的样本"
            );
            if at > previous {
                readings += 1;
            }
            previous = at;
            let index = player.frame_index().context("缺少画面时间表")?;
            let end = player
                .source
                .frame_starts
                .get(index + 1)
                .copied()
                .unwrap_or(player.info.seconds);
            max_late = max_late.max(at - end);
            if at - origin >= delta {
                ensure!(readings > 0 && audit.calls.load(Ordering::Relaxed) > 0);
                // 此处仅对比界面帧与已离开设备缓冲区的音频，无法获知物理输出延迟。
                println!(
                    "device_phase track={} speed={} rate={} readings={readings} media_ms={:.2} consumed_ms={:.2} wall_ms={:.2} max_update_ms={:.3} opening_ticks={opening_ticks} max_video_late_ms={:.2}",
                    player.track + 1,
                    speed.factor(),
                    sink.state.rate.load(Ordering::Acquire),
                    (at - origin) * 1000.,
                    output * 1000.,
                    started.elapsed().as_secs_f64() * 1000.,
                    max_update.as_secs_f64() * 1000.,
                    max_late * 1000.
                );
                return Ok(());
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
}

/// 观察者仅在创建播放器的线程生效。提前失败时也要在退栈中解除绑定。
struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        ACTIVE.with(|slot| {
            slot.take();
        });
    }
}

fn observe() -> (Arc<Audit>, Reset) {
    let audit = Arc::new(Audit::default());
    ACTIVE.with(|slot| assert!(slot.replace(Some(audit.clone())).is_none()));
    (audit, Reset)
}

#[test]
#[ignore = "显式提供 BETTER_CUI_DEVICE_CLOCK=1 及 BETTER_CUI_DEVICE_DUAL 双轨样例，需要默认声卡"]
fn silent_device_transport() -> Result<()> {
    ensure!(std::env::var("BETTER_CUI_DEVICE_CLOCK").as_deref() == Ok("1"));
    let path = PathBuf::from(std::env::var_os("BETTER_CUI_DEVICE_DUAL").context("缺少双轨测试片")?);
    ensure!(media::internal_only() && path.ends_with("second-default.mp4"));
    let mut meter = Meter::new()?;
    let (_, source) = media::local(&path)?;
    let info = source.media.context("缺少视频")?;
    ensure!(
        info.size == [160, 96]
            && info.seconds == 2.
            && info.tracks.count == 2
            && info.tracks.default == 1
            && source.frame_starts.len() == 48
    );
    let (audit, _reset) = observe();
    let ctx = egui::Context::default();
    let (mut p, tail) = Player::measure_once(Arc::new(source))?;
    p.set_volume(0);
    p.set_muted(false);
    assert_eq!(p.track, 1);
    // 人工延迟首帧到达，直接确认硬件回调就绪后没有消耗开头的 PCM。
    p.prepare_audio();
    let timeout = Instant::now() + Duration::from_secs(8);
    while audit.calls.load(Ordering::Acquire) < 3 {
        ensure!(Instant::now() < timeout, "声卡没有进入预备状态");
        audit.verify()?;
        thread::sleep(Duration::from_millis(2));
    }
    let sink = p.audio.as_ref().unwrap();
    ensure!(p.waiting && p.clock.is_none() && !sink.state.started.load(Ordering::Acquire));
    ensure!(sink.elapsed() == (0., false) && p.position() == 0.);
    println!(
        "device_preroll callbacks={} delivered=0 clock=0",
        audit.calls.load(Ordering::Relaxed)
    );
    advance(&mut p, &ctx, &mut meter, &audit, Speed::Normal, 0.25)?;
    p.toggle();
    let frozen = p.position();
    let frame = p.frame.clone().context("缺少暂停画面")?;
    thread::sleep(Duration::from_millis(120));
    p.update(&ctx);
    assert!(p.audio.is_none() && p.clock.is_none() && p.position() == frozen);
    assert!(Arc::ptr_eq(&frame, p.frame.as_ref().unwrap()));

    p.seek(0.5);
    let deadline = Instant::now() + Duration::from_secs(5);
    while p.waiting {
        p.update(&ctx);
        meter.sample()?;
        ensure!(
            p.error.is_empty() && Instant::now() < deadline,
            "暂停定位失败"
        );
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!((p.position(), p.frame_index()), (0.5, Some(12)));
    assert!(!p.playing && p.audio.is_none());
    p.toggle();
    advance(&mut p, &ctx, &mut meter, &audit, Speed::Normal, 0.15)?;
    let pos = p.position();
    p.select_track(0);
    assert_eq!((p.track, p.position()), (0, pos));
    assert!(p.audio.is_none() && p.clock.is_none() && p.playing);
    advance(&mut p, &ctx, &mut meter, &audit, Speed::Normal, 0.15)?;
    // 用真实已启动流注入与 CPAL 错误回调相同的状态，不拔设备、不更改系统设置。
    // 重开后要真正取得新的样本时钟，旧请求仍被测试持有也不能阻止释放设备。
    let lost = p.audio.as_ref().unwrap().state.clone();
    let interrupted = p.position();
    lost.failed.store(true, Ordering::Release);
    p.update(&ctx);
    ensure!(p.muted && p.error.contains("音频输出中断") && p.position() == interrupted);
    ensure!(p.audio.is_none() && lost.cancelled.load(Ordering::Acquire));
    audit.released()?;
    p.set_muted(false);
    advance(&mut p, &ctx, &mut meter, &audit, Speed::Normal, 0.1)?;
    ensure!(!Arc::ptr_eq(&lost, &p.audio.as_ref().unwrap().state));
    println!("device_reopen failure=injected same_device_retry=ok");
    p.set_speed(Speed::Half);
    advance(&mut p, &ctx, &mut meter, &audit, Speed::Half, 0.15)?;
    let reused = audit.reused.load(Ordering::Relaxed);
    println!("device_reuse track_and_speed={reused}");
    ensure!(reused >= 2, "切轨和变速未保留同一默认端点");
    let previous = p.audio.as_ref().unwrap().state.clone();
    let origin = p.origin;
    let endpoint = if std::env::var("BETTER_CUI_SECOND_OUTPUT").as_deref() == Ok("1") {
        audit.alternate_output.store(true, Ordering::Release);
        "different"
    } else {
        audit.change_default.store(true, Ordering::Release);
        "same"
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    // 轮询时保持正常视频刷新，不能因测试本身停绘 250 ms 而跳过视频帧。
    while !previous.cancelled.load(Ordering::Acquire) {
        ensure!(Instant::now() < deadline, "未收到端点切换");
        p.update(&ctx);
        meter.sample()?;
        audit.verify()?;
        ensure!(p.playing && !p.muted && p.error.is_empty(), "{}", p.error);
        thread::sleep(Duration::from_millis(2));
    }
    ensure!(previous.reroute.load(Ordering::Acquire));
    let rate = previous.rate.load(Ordering::Acquire);
    let consumed = previous.clock.load(Ordering::Acquire);
    let expected = origin + consumed as f64 / rate as f64 * Speed::Half.factor();
    ensure!(p.position() == expected && p.origin == expected && p.track == 0);
    ensure!(previous.cancelled.load(Ordering::Acquire));
    ensure!(!Arc::ptr_eq(
        &previous,
        &p.audio.as_ref().context("未切换输出")?.state
    ));
    advance(&mut p, &ctx, &mut meter, &audit, Speed::Half, 0.08)?;
    println!(
        "device_default changed=injected endpoint={endpoint} consumed={consumed} rate={rate} speed=0.5 resume=match"
    );
    p.set_speed(Speed::Double);
    advance(&mut p, &ctx, &mut meter, &audit, Speed::Double, 0.25)?;

    // 应按第二段连续流的末尾自行停止，不能靠错误后退回静音或用户手动暂停结束。
    let deadline = Instant::now() + Duration::from_secs(8);
    while p.playing {
        p.update(&ctx);
        meter.sample()?;
        ensure!(!p.muted && p.volume == 0 && p.error.is_empty() && Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    p.verify_tail(&tail)?;
    assert!(p.audio.is_none() && p.decoder.is_none() && p.clock.is_none());
    audit.released()?;
    meter.report()?;
    println!(
        "device_clock callbacks={} max_cpal_lead_us={} gain=0 silent=true pause=ok seek=ok switched=ok released=true",
        audit.calls.load(Ordering::Relaxed),
        audit.lead_us.load(Ordering::Relaxed)
    );
    Ok(())
}

/// 使用 mux_sync.py 的第一轨完整播放。音画时间表与闪烁位置分别复核，
/// 非闪烁帧的重复黑色不能单独当作无丢帧的证据，因此还核对每次交付的帧号。
#[test]
#[ignore = "需要默认声卡、BETTER_CUI_DEVICE_CLOCK=1 及 BETTER_CUI_DEVICE_MUX 长片"]
fn silent_device_mux() -> Result<()> {
    const FRAMES: usize = 1500;
    const SECONDS: f64 = 62.5;
    const FLASH: [usize; 14] = [
        1, 119, 240, 361, 480, 599, 720, 841, 959, 1080, 1201, 1319, 1440, 1499,
    ];
    ensure!(std::env::var("BETTER_CUI_DEVICE_CLOCK").as_deref() == Ok("1"));
    let path = PathBuf::from(
        std::env::var_os("BETTER_CUI_DEVICE_MUX").context("需要 mux_sync.py 的成片")?,
    );
    ensure!(media::internal_only() && path.ends_with("result.mp4"));
    // 脚本显式标明片源规格，避免误把低分辨率样片算作 4K 设备验收。
    let uhd = std::env::var("BETTER_CUI_DEVICE_UHD").as_deref() == Ok("1");
    let size = if uhd { [3840, 2160] } else { [160, 96] };
    let preview = if uhd { [1920, 1080] } else { size };
    let mut meter = Meter::new()?;
    let (_, source) = media::local(&path)?;
    let info = source.media.context("缺少视频")?;
    ensure!(
        info.size == size
            && info.seconds == SECONDS
            && info.tracks.count == 2
            && info.tracks.default == 0
            && source.frame_starts.len() == FRAMES
            && source
                .frame_starts
                .iter()
                .enumerate()
                .all(|(i, &t)| (t - i as f64 / 24.).abs() < 1e-9),
        "测试片的画面或轨道元数据不符"
    );
    let (audit, _reset) = observe();
    let ctx = egui::Context::default();
    let (mut p, tail) = Player::measure_once(Arc::new(source))?;
    p.set_volume(0);
    p.set_muted(false);
    let started = Instant::now();
    let deadline = started + Duration::from_secs(120);
    let mut last_update = started;
    let mut previous = 0.;
    let mut readings = 0;
    let mut flashes = 0;
    let mut next_frame = 0;
    let mut skipped = 0;
    let mut max_late = 0.0_f64;
    let mut max_start = 0.0_f64;
    let mut max_gap = Duration::ZERO;
    let mut first_gap = Duration::ZERO;
    let mut second_gap = Duration::ZERO;
    let mut steady_gap = Duration::ZERO;
    // 只保留只读计数器引用，不持有设备。片尾 Player 主动销毁 Sink 后仍可核对总交付量。
    let mut clock: Option<Arc<State>> = None;
    let mut rate = 0;
    while p.playing {
        ensure!(Instant::now() < deadline, "完整播放超时");
        let delivered = p.frames;
        let before = p.audio.as_ref().map_or(0., |sink| sink.elapsed().0);
        p.update(&ctx);
        meter.sample()?;
        audit.verify()?;
        ensure!(p.error.is_empty(), "{}", p.error);
        ensure!(p.track == 0 && p.speed == Speed::Normal && !p.muted && p.volume == 0);
        if !p.waiting {
            let at = p.position();
            if let Some(sink) = &p.audio {
                ensure!(sink.state.volume.load(Ordering::Relaxed) == 0);
                let counter = clock.get_or_insert_with(|| sink.state.clone());
                ensure!(
                    Arc::ptr_eq(counter, &sink.state),
                    "连续播放期间重新打开了声卡"
                );
                rate = sink.state.rate.load(Ordering::Acquire);
                let after = sink.elapsed().0;
                ensure!(
                    p.origin == 0. && before <= at + 1e-9 && at <= after + 1e-9,
                    "未跟随设备消费时钟"
                );
                if at > previous {
                    readings += 1;
                }
            } else {
                // 采样率换算可能留下极短尾差。只有最后 1 ms 可由墙钟补齐。
                ensure!(at >= SECONDS - 0.001, "声卡提前停止");
            }
            ensure!(at >= previous && at <= SECONDS);
            previous = at;
            if p.frames != delivered {
                let index = p.frame_index().context("缺少画面序号")?;
                ensure!(index >= next_frame && index < FRAMES, "画面序号重复或逆序");
                skipped += index - next_frame;
                next_frame = index + 1;
                let image = p.frame.as_ref().context("缺少画面像素")?;
                // 每张画面都检查实际解码器。即使末帧能匹配，途中静默退回
                // OpenH264 的结果也不能计作 MF 全片播放。
                if uhd {
                    ensure!(
                        p.backend == "in_process_mf_cpu",
                        "第 {index} 帧未使用 MF 软件解码"
                    );
                }
                ensure!(image.resolution() == preview, "第 {index} 帧预览尺寸错误");
                let white = image[(preview[0] / 2, preview[1] / 2)].r() > 128;
                ensure!(white == FLASH.contains(&index), "第 {index} 帧闪烁标志不符");
                flashes += usize::from(white);
                // 统计每张新画面首次出现时已过的媒体时间，另统计画面过期仍未替换的时长。
                // 两者均按设备已消费帧计时，不包含物理显示和声学传播延迟。
                let offset = at - p.source.frame_starts[index];
                ensure!(offset >= -1e-9, "提前交付了未来画面");
                max_start = max_start.max(offset);
                let now = Instant::now();
                if delivered > 0 {
                    // 首帧可见后才启动设备。分别记录启动等待与稳定播放，保留含等待的峰值。
                    let gap = now - last_update;
                    max_gap = max_gap.max(gap);
                    if delivered == 1 {
                        second_gap = gap;
                    } else {
                        steady_gap = steady_gap.max(gap);
                    }
                } else {
                    first_gap = now - started;
                }
                last_update = now;
            }
            let end = p
                .source
                .frame_starts
                .get(next_frame)
                .copied()
                .unwrap_or(SECONDS);
            max_late = max_late.max(at - end);
        }
        thread::sleep(Duration::from_millis(2));
    }
    p.verify_tail(&tail)?;
    println!(
        "device_mux_first_frame_ms={:.2}",
        first_gap.as_secs_f64() * 1000.
    );
    println!("device_mux_decoder={} frames={}", p.backend, p.frames);
    println!(
        "device_mux_cadence first_to_second_ms={:.2} steady_max_ms={:.2}",
        second_gap.as_secs_f64() * 1000.,
        steady_gap.as_secs_f64() * 1000.
    );
    ensure!(p.audio.is_none() && p.decoder.is_none() && p.clock.is_none() && next_frame == FRAMES);
    ensure!(p.frames + skipped == FRAMES && readings > 0 && rate > 0);
    ensure!(
        audit.calls.load(Ordering::Relaxed) > 0,
        "没有观察到静音回调"
    );
    let consumed = clock
        .context("未取得真实声卡时钟")?
        .clock
        .load(Ordering::Relaxed);
    let error = consumed as f64 / f64::from(rate) - SECONDS;
    audit.released()?;
    audit.verify_drained(consumed)?;
    audit.stages()?;
    meter.report()?;
    println!(
        "device_mux track=1 gain=0 silent=true rate={rate} callbacks={} readings={readings} consumed={consumed} error_ms={:.4} wall_ms={:.2} max_cpal_lead_us={} frames={} skipped={skipped} flashes={flashes}/14 max_gap_ms={:.2} max_start_offset_ms={:.2} max_video_late_ms={:.2} tail=match released=true",
        audit.calls.load(Ordering::Relaxed),
        error * 1000.,
        started.elapsed().as_secs_f64() * 1000.,
        audit.lead_us.load(Ordering::Relaxed),
        p.frames,
        max_gap.as_secs_f64() * 1000.,
        max_start * 1000.,
        max_late * 1000.
    );
    ensure!(
        error.abs() <= 0.001,
        "实际交付的音频长度与成片相差超过 1 ms"
    );
    ensure!(skipped == 0 && p.frames == FRAMES, "连续播放发生跳帧");
    ensure!(flashes == FLASH.len(), "有闪烁标记未交付");

    // 同一成片倒序跳至白闪及它前一帧。检查真正交付的像素，避免误用帧号标签，
    // 也不能让保留的片尾图或尚未完成的旧定位请求冒充新预览。
    let mut probe = Meter::new()?;
    let mut delays = vec![];
    for &mark in FLASH.iter().rev() {
        for index in [mark - 1, mark] {
            let last = p.frame.clone().context("缺少上一张画面")?;
            let at = if index == FRAMES - 1 {
                SECONDS
            } else {
                (index as f64 + 0.1) / 24.
            };
            let begin = Instant::now();
            p.scrub_to(at, &ctx);
            while p.frame.as_ref().is_some_and(|f| Arc::ptr_eq(f, &last)) {
                ensure!(
                    begin.elapsed() < Duration::from_secs(6),
                    "第 {index} 帧拖动预览超时"
                );
                p.update(&ctx);
                probe.sample()?;
                thread::sleep(Duration::from_millis(2));
            }
            let frame = p.frame.as_ref().context("预览为空")?;
            ensure!(frame.resolution() == preview && p.frame_index() == Some(index));
            ensure!(
                (frame[(preview[0] / 2, preview[1] / 2)].r() > 128) == (index == mark),
                "拖动帧 {index} 错位"
            );
            ensure!(!uhd || p.backend == "in_process_mf_cpu");
            ensure!(p.audio.is_none() && p.clock.is_none() && p.frames == FRAMES && !p.playing);
            delays.push(begin.elapsed().as_secs_f64() * 1000.);
        }
    }
    delays.sort_by(f64::total_cmp);
    probe.report()?;
    println!(
        "mux_scrub positions={} flashes={} median_ms={:.2} max_ms={:.2} clock=idle",
        delays.len(),
        FLASH.len(),
        (delays[13] + delays[14]) / 2.,
        delays[27]
    );
    Ok(())
}

/// 原版 VHS 样例在最后一帧中途结束声音，修复版应交付到整分钟。
/// 两个预期都独立于播放器的帧表。59.99 秒定位可区分静音尾部与真实音频。
#[test]
#[ignore = "显式指定验证目录、内部解码和默认设备的零增益测试"]
fn silent_device_minute_tails() -> Result<()> {
    ensure!(
        std::env::var("BETTER_CUI_DEVICE_CLOCK").as_deref() == Ok("1") && media::internal_only()
    );
    let dir = PathBuf::from(std::env::var_os("BETTER_CUI_MINUTE").context("缺少一分钟测试目录")?);
    let ctx = egui::Context::default();
    let mut meter = Meter::new()?;
    for name in ["mux.mp4", "vhs.mp4"] {
        let (_, source) = media::local(&dir.join(name))?;
        ensure!(source.frame_starts.len() == 1500);
        let source = Arc::new(source);
        for start in [59.0, 59.96, 59.99] {
            let (audit, _reset) = observe();
            let (mut p, tail) = Player::measure_once(source.clone())?;
            ensure!((p.info.seconds - 60.).abs() < 1e-6);
            p.set_volume(0);
            p.set_muted(false);
            p.seek(start);
            let mut previous = start;
            let mut state = None;
            let deadline = Instant::now() + Duration::from_secs(10);
            while p.playing {
                ensure!(Instant::now() < deadline, "片尾播放超时 {name} {start}");
                p.update(&ctx);
                meter.sample()?;
                audit.verify()?;
                ensure!(
                    p.error.is_empty() && !p.muted && p.volume == 0,
                    "片尾设备出错 {}",
                    p.error
                );
                ensure!(
                    p.at + 1e-9 >= previous && p.at <= 60.000001,
                    "片尾时钟倒退或越界"
                );
                previous = p.at;
                if let Some(sink) = &p.audio {
                    let counter = state.get_or_insert_with(|| sink.state.clone());
                    ensure!(Arc::ptr_eq(counter, &sink.state), "片尾重开设备");
                }
                thread::sleep(Duration::from_millis(2));
            }
            audit.released()?;
            p.verify_tail(&tail)?;
            let clock = state.context("未请求设备")?;
            let rate = clock.rate.load(Ordering::Acquire);
            let delivered = clock.clock.load(Ordering::Relaxed);
            audit.verify_drained(delivered)?;
            let end = if name == "mux.mp4"
                || std::env::var("BETTER_CUI_VHS_EXACT").as_deref() == Ok("1")
            {
                60.
            } else {
                2644986. / 44100.
            };
            let expected = (end - start).max(0.) * f64::from(rate);
            ensure!(
                rate > 0 && (delivered as f64 - expected).abs() <= 2.,
                "{name} {start} 音频应交付 {expected} 点，实际 {delivered}"
            );
            println!(
                "device_minute file={name} seek={start} rate={rate} delivered={delivered} gain=0 tail=match"
            );
        }
    }
    meter.report()
}

/// 只读本机合成的双轨图案，验证实际声卡首次消费及后续冷重开。窗口提交另由可视探针覆盖。
#[test]
#[ignore = "需要双轨样例与默认音频设备"]
fn silent_startup() -> Result<()> {
    ensure!(
        std::env::var("BETTER_CUI_DEVICE_CLOCK").as_deref() == Ok("1") && media::internal_only()
    );
    let path = PathBuf::from(std::env::var_os("BETTER_CUI_DEVICE_DUAL").context("需要双轨样例")?);
    ensure!(path.ends_with("second-default.mp4") || path.ends_with("result.mp4"));
    let (_, source) = media::local(&path)?;
    ensure!(
        source
            .media
            .is_some_and(|i| i.video && i.tracks.count == 2 && i.seconds >= 2.)
    );
    let ctx = egui::Context::default();
    let source = Arc::new(source);
    for trial in 0..5 {
        let (audit, _reset) = observe();
        let mut p = Player::new(source.clone(), 1920);
        p.set_volume(0);
        p.set_muted(false);
        let begin = Instant::now();
        let mut first = None;
        let mut second = None;
        let mut max_update = Duration::ZERO;
        while p.frames < 2 || audit.drained.load(Ordering::Relaxed) == 0 {
            ensure!(begin.elapsed() < Duration::from_secs(15), "启动超时");
            let now = Instant::now();
            p.update(&ctx);
            max_update = max_update.max(now.elapsed());
            ensure!(!p.muted && p.error.is_empty(), "{}", p.error);
            // 分开记录收到两张新画面的时刻，不能把轮询最后一次休眠算入间隔。
            if p.frames == 1 && first.is_none() {
                ensure!(p.frame_index() == Some(0), "首帧序号有误");
                first = Some(begin.elapsed());
            }
            if p.frames == 2 && second.is_none() {
                ensure!(p.frame_index() == Some(1), "跳过了第二帧");
                second = Some(begin.elapsed());
            }
            thread::sleep(Duration::from_millis(2));
        }
        let first = first.context("没有交付首帧")?;
        println!(
            "trial={trial} first_ms={:.2} gap_ms={:.2} max_update_ms={:.2}",
            first.as_secs_f64() * 1000.,
            (second.context("没有交付第二帧")? - first).as_secs_f64() * 1000.,
            max_update.as_secs_f64() * 1000.
        );
        drop(p);
        audit.released()?;
        audit.stages()?;
    }
    Ok(())
}

/// 同一进程、同一端点交替强制重开与正常换源，减少系统设备预热对两组数据的影响。
/// 计时终点为界面首次看见新音源的已消费样本，不是调用 play 的时刻。
#[test]
#[ignore = "需要双轨样例与默认音频设备"]
fn silent_handoff() -> Result<()> {
    ensure!(
        std::env::var("BETTER_CUI_DEVICE_CLOCK").as_deref() == Ok("1") && media::internal_only()
    );
    let path = PathBuf::from(std::env::var_os("BETTER_CUI_DEVICE_DUAL").context("需要双轨样例")?);
    ensure!(path.ends_with("second-default.mp4"));
    let (_, source) = media::local(&path)?;
    ensure!(
        source
            .media
            .is_some_and(|i| i.video && i.tracks.count == 2 && i.seconds == 2.)
    );
    let ctx = egui::Context::default();
    let (audit, _reset) = observe();
    let mut p = Player::new(Arc::new(source), 640);
    p.set_volume(0);
    p.set_muted(false);
    p.looping = false;
    let mut readings = [
        [Vec::new(), Vec::new()],
        [Vec::new(), Vec::new()],
        [Vec::new(), Vec::new()],
    ];
    let wait = |p: &mut Player| -> Result<f64> {
        let from = p.position();
        let t = Instant::now();
        while p.position() <= from {
            ensure!(t.elapsed() < Duration::from_secs(8), "启动超时");
            p.update(&ctx);
            audit.verify()?;
            ensure!(
                p.playing && !p.muted && p.error.is_empty() && p.volume == 0,
                "{}",
                p.error
            );
            if p.position() > from {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        let elapsed = t.elapsed().as_secs_f64() * 1000.;
        let state = &p.audio.as_ref().context("缺少新音源")?.state;
        ensure!(
            state.clock.load(Ordering::Acquire) > 0 && !state.cancelled.load(Ordering::Acquire)
        );
        Ok(elapsed)
    };
    let cold = wait(&mut p)?;
    for round in 0..6 {
        for reuse in [round % 2, 1 - round % 2] {
            for (action, values) in readings.iter_mut().enumerate() {
                let old = p.audio.as_ref().unwrap().state.clone();
                let before = audit.reused.load(Ordering::Relaxed);
                let start = Instant::now();
                if reuse == 0 {
                    // 仅对照组按原逻辑先释放 Sink，后续仍走完整的真实播放器。
                    p.audio = None;
                }
                match action {
                    0 => p.select_track(1 - p.track),
                    1 => p.set_speed(if p.speed == Speed::Half {
                        Speed::Normal
                    } else {
                        Speed::Half
                    }),
                    _ => p.seek(if p.position() < 0.5 { 0.8 } else { 0.1 }),
                }
                ensure!(old.cancelled.load(Ordering::Acquire) && p.audio.is_none());
                let since = start.elapsed().as_secs_f64() * 1000.;
                let ms = since + wait(&mut p)?;
                ensure!(
                    audit.reused.load(Ordering::Relaxed) - before == reuse as u32,
                    "设备流复用与预期不符"
                );
                ensure!(!Arc::ptr_eq(&old, &p.audio.as_ref().unwrap().state));
                values[reuse].push(ms);
            }
        }
    }
    // 快速连续切换三次。中间请求即使已经入队，也不应为最后一次再开流。
    let opened = audit.opened.load(Ordering::Relaxed);
    for speed in [Speed::Half, Speed::Double, Speed::Normal] {
        p.set_speed(speed);
        p.prepare_audio();
    }
    wait(&mut p)?;
    ensure!(audit.opened.load(Ordering::Relaxed) == opened && p.speed == Speed::Normal);
    println!("handoff_burst speed_changes=3 extra_opens=0");
    p.set_muted(true);
    audit.released()?;
    for (label, mut values) in ["track", "speed", "seek"].into_iter().zip(readings) {
        let medians = values.each_mut().map(|list| {
            list.sort_by(f64::total_cmp);
            (list[2] + list[3]) * 0.5
        });
        println!(
            "handoff={label} pairs=6 reopen_ms={:.2} reuse_ms={:.2} cold_ms={cold:.2}",
            medians[0], medians[1]
        );
    }
    ensure!(audit.reused.load(Ordering::Relaxed) >= 19);
    Ok(())
}

/// 在实际 slider 上发送按下、移动和松手。全程真实零增益 WASAPI 输出，
/// 旧轨不再计时，复用时仅新轨允许在首张定位画面交付后推进。
#[test]
#[ignore = "需要双轨样片、Windows 默认设备和显式授权"]
fn silent_scrub() -> Result<()> {
    ensure!(
        std::env::var("BETTER_CUI_DEVICE_CLOCK").as_deref() == Ok("1") && media::internal_only()
    );
    let path = PathBuf::from(std::env::var_os("BETTER_CUI_DEVICE_DUAL").context("缺少测试片")?);
    ensure!(path.ends_with("second-default.mp4"));
    let (_, source) = media::local(&path)?;
    ensure!(
        source.frame_starts.len() == 48
            && source
                .media
                .is_some_and(|i| i.tracks.count == 2 && i.seconds == 2.)
    );
    let (audit, _reset) = observe();
    let mut meter = Meter::new()?;
    let mut p = Player::new(Arc::new(source), 640);
    p.set_volume(0);
    p.looping = false;
    let mouse = media::scrub::Pointer::new(&mut p);
    p.set_muted(false);
    let resume = |player: &mut Player| -> Result<f64> {
        let start = Instant::now();
        let origin = player.position();
        while player.position() <= origin {
            ensure!(start.elapsed() < Duration::from_secs(8), "松手后音频未推进");
            player.update(&mouse.ctx);
            audit.verify()?;
            ensure!(
                player.playing && !player.muted && player.volume == 0 && player.error.is_empty(),
                "{}",
                player.error
            );
            if player.waiting {
                ensure!(player.audio.as_ref().unwrap().elapsed().0 == 0.);
            }
            thread::sleep(Duration::from_millis(1));
        }
        ensure!(!player.waiting && player.audio.as_ref().unwrap().elapsed().0 > 0.);
        Ok(start.elapsed().as_secs_f64() * 1000.)
    };
    resume(&mut p)?;
    let mut timings = vec![];
    for target in [0.7, 0.25, 0.55] {
        let old = p.audio.as_ref().unwrap().state.clone();
        let silent = audit.silent_holds.load(Ordering::Acquire);
        let reused = audit.reused.load(Ordering::Acquire);
        mouse.send(&mut p, 0.4, Some(true));
        ensure!(p.scrub.is_some() && old.cancelled.load(Ordering::Acquire));
        mouse.send(&mut p, target, None);
        let frozen = p.position();
        let started = Instant::now();
        let mut paused_clock = None;
        while started.elapsed() < Duration::from_millis(260) {
            mouse.send(&mut p, target, None);
            ensure!(p.clock.is_none() && p.position() == frozen);
            if audit.silent_holds.load(Ordering::Acquire) > silent {
                let clock = old.clock.load(Ordering::Acquire);
                ensure!(*paused_clock.get_or_insert(clock) == clock);
            }
            meter.sample()?;
            thread::sleep(Duration::from_millis(5));
        }
        ensure!(paused_clock.is_some() && audit.opened.load(Ordering::Acquire) == 1);
        let release = Instant::now();
        mouse.send(&mut p, target, Some(false));
        let next = &p.audio.as_ref().context("松手未启动声音")?.state;
        ensure!(
            p.scrub.is_none()
                && !Arc::ptr_eq(&old, next)
                && !next.started.load(Ordering::Acquire)
                && next.clock.load(Ordering::Acquire) == 0
        );
        resume(&mut p)?;
        timings.push(release.elapsed().as_secs_f64() * 1000.);
        ensure!(audit.reused.load(Ordering::Acquire) == reused + 1);
        ensure!(old.clock.load(Ordering::Acquire) == paused_clock.unwrap());
    }
    // 按住并停止重绘。设备必须自行退出，不能靠下次指针或重绘事件释放。
    let begin = Instant::now();
    mouse.send(&mut p, 0.3, Some(true));
    ensure!(p.scrub.is_some());
    audit.released()?;
    let elapsed = begin.elapsed();
    ensure!(elapsed >= SCRUB_HOLD && elapsed < SCRUB_HOLD + Duration::from_secs(2));
    mouse.send(&mut p, 0.3, Some(false));
    let reopen = resume(&mut p)?;
    ensure!(audit.opened.load(Ordering::Acquire) == 2);
    mouse.send(&mut p, 0.4, Some(true));
    p.toggle();
    audit.released()?;
    ensure!(p.audio.is_none() && !p.playing);
    meter.report()?;
    timings.sort_by(f64::total_cmp);
    println!(
        "scrub_drag reused=3 holds={} median_ms={:.2} timeout_ms={} reopen_ms={reopen:.2} pause=ok",
        audit.silent_holds.load(Ordering::Acquire),
        timings[1],
        elapsed.as_millis()
    );
    Ok(())
}
