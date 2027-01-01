//! 旧版颜色转换与新路径消费相同的解码平面，参考图每次只保留一帧。
//! 大样片检查默认跳过，长片由显式路径提供，测试只保留少量基准帧。
use super::*;
use std::time::Instant;

pub(super) fn same(a: &ColorImage, b: &ColorImage, number: usize) {
    assert_eq!(a.resolution(), b.resolution());
    if let Some(at) = a.pixels().iter().zip(b.pixels()).position(|(x, y)| x != y) {
        panic!(
            "frame={number} pixel={at} actual={:?} expected={:?}",
            a.pixels()[at],
            b.pixels()[at]
        );
    }
}
#[test]
fn uhd_reduction_and_fallback() -> Result<()> {
    let mut movie = Movie::open(File::open("examples/timing.mp4")?)?;
    let mut count = 0;
    movie.run(0., &AtomicBool::new(false), |_, frame| {
        for size in [
            [160, 88],
            [80, 44],
            [40, 22],
            [159, 87],
            [320, 176],
            [53, 29],
        ] {
            #[cfg(target_arch = "x86_64")]
            if std::is_x86_feature_detected!("avx2") {
                assert_eq!(
                    reduce::reduce(frame, size).is_some(),
                    [160, 80, 40].contains(&size[0])
                );
            }
            same(&convert(frame, size), &original(frame, size), count);
            count += 1;
        }
        true
    })?;
    assert_eq!(count, 126);
    println!("uhd_small samples={count} changed=0");
    Ok(())
}

#[test]
fn uhd_full_movie_and_seeks() -> Result<()> {
    if std::env::var("BETTER_CUI_UHD_TEST").as_deref() != Ok("1") {
        return Ok(());
    }
    let path = Path::new("target/uhd-30.mp4");
    let mut movie = Movie::open(File::open(path)?)?;
    ensure!(
        movie.info.size == [3840, 2160]
            && movie.count == 150
            && !movie.info.has_audio()
            && (movie.info.seconds - 5.).abs() < 1e-6
            && !movie.info.variable,
        "4K 校准片不匹配"
    );
    let cancel = AtomicBool::new(false);
    let mut n = 0usize;
    let mut pixels = 0usize;
    let mut timing = [vec![], vec![]];
    let mut refs = std::collections::BTreeMap::new();
    let seeks = [0usize, 1, 29, 30, 31, 59, 92, 149];
    movie.run(0., &cancel, |end, frame| {
        assert!((end - (n + 1) as f64 / 30.).abs() < 1e-8);
        // 交替先后顺序，避免总是让同一条路径先读入 YUV 平面。
        let mut images = [None, None];
        let size = [1920, 1080];
        for j in [n % 2, 1 - n % 2] {
            let start = Instant::now();
            images[j] = Some(if j == 0 {
                original(frame, size)
            } else {
                convert(frame, size)
            });
            timing[j].push(start.elapsed().as_micros());
        }
        let [Some(expected), Some(actual)] = images else {
            unreachable!()
        };
        same(&actual, &expected, n);
        pixels += size[0] * size[1];
        if seeks.contains(&n) {
            refs.insert(n, expected);
            for other in [[640, 360], [480, 270]] {
                same(&convert(frame, other), &original(frame, other), n);
                pixels += other[0] * other[1];
            }
        }
        n += 1;
        true
    })?;
    assert_eq!(n, 150);
    for (i, times) in timing.iter_mut().enumerate() {
        times.sort_unstable();
        println!(
            "uhd_conversion path={} p50_us={} p95_us={}",
            ["previous", "current"][i],
            times[75],
            times[142]
        );
    }
    // 使用真正的播放器执行暂停定位，包含关键帧两侧、最后一帧和多次跳转。
    let (_, source) = crate::media::local(path)?;
    let mut p = Player::new(Arc::new(source), 1920);
    let ctx = egui::Context::default();
    p.playing = false;
    for rank in [149usize, 0, 30, 29, 31, 1, 92, 59] {
        p.seek(0.7);
        p.seek(3.4);
        p.seek(if rank == 149 { 5. } else { rank as f64 / 30. });
        let start = Instant::now();
        while p.waiting {
            p.update(&ctx);
            ensure!(p.error.is_empty(), "{}", p.error);
            ensure!(start.elapsed() < Duration::from_secs(8), "4K 定位超时");
            std::thread::sleep(Duration::from_millis(1));
        }
        same(p.frame.as_ref().unwrap(), &refs[&rank], rank);
        assert!(p.decoder.is_none());
    }
    // 最后一轮暂停定位于第 59 号显示帧。新管道在确认同一画面前不能计时。
    let frozen = p.frame.as_ref().unwrap().clone();
    p.toggle();
    let start = Instant::now();
    loop {
        p.update(&ctx);
        ensure!(
            p.error.is_empty() && start.elapsed() < Duration::from_secs(8),
            "恢复播放超时"
        );
        if !p.waiting {
            break;
        }
        assert!(p.clock.is_none() && Arc::ptr_eq(&frozen, p.frame.as_ref().unwrap()));
        std::thread::sleep(Duration::from_millis(1));
    }
    same(p.frame.as_ref().unwrap(), &frozen, 59);
    assert!(p.decoder.is_some() && p.clock.is_some());
    p.toggle();
    assert!(p.decoder.is_none() && p.clock.is_none());
    same(p.frame.as_ref().unwrap(), &frozen, 59);
    println!("uhd_pause frame=59 release=match resumed=match clock=after_frame");
    // 只保留片尾一帧时就让另一线程预读片头。人为制造 2 秒主线程停顿，
    // 任何跨界多读都可能跳过片头，甚至在 poll 中无限消费下一轮。
    if std::thread::available_parallelism().is_ok_and(|n| n.get() >= 4) {
        let wait = |p: &mut Player| -> Result<()> {
            let t = Instant::now();
            while p.waiting {
                p.update(&ctx);
                ensure!(
                    p.error.is_empty() && t.elapsed() < Duration::from_secs(8),
                    "回绕等待超时"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        };
        p.seek(5.);
        p.toggle();
        wait(&mut p)?;
        same(p.frame.as_ref().unwrap(), &refs[&149], 149);
        std::thread::sleep(Duration::from_millis(150));
        p.clock = Some(Instant::now() - Duration::from_secs(2));
        p.update(&ctx);
        assert!(p.waiting && p.loops == 1 && p.decoder.is_some() && p.clock.is_none());
        same(p.frame.as_ref().unwrap(), &refs[&149], 149);
        wait(&mut p)?;
        same(p.frame.as_ref().unwrap(), &refs[&0], 0);
        // 当用户在循环流已打开后取消循环，片尾停止并释放已有预读队列。
        p.seek(5.);
        wait(&mut p)?;
        p.looping = false;
        p.clock = Some(Instant::now() - Duration::from_secs(2));
        p.update(&ctx);
        assert!(!p.playing && p.loops == 1 && p.decoder.is_none());
        same(p.frame.as_ref().unwrap(), &refs[&149], 149);
        println!(
            "uhd_loop from=149 stall_ms=2000 tail=match first=match disabled=stopped release=match"
        );
    }
    println!(
        "uhd_movie frames={n} pixels={pixels} changed=0 poster_checks=8 hover_checks=8 seeks=8 stale=0"
    );
    Ok(())
}

/// 单路完整解码与双路分段解码逐像素核对，覆盖 B 帧、同步点前的跳转和尾段排空。
/// 只保留当前参考帧，避免把整个 4K 批次缓存到内存。
fn compare_parts(
    path: &Path,
    start: f64,
    size: [usize; 2],
    want: usize,
    repeats: usize,
) -> Result<()> {
    let stop = AtomicBool::new(false);
    let mut single = Movie::open(File::open(path)?)?;
    let mut count = 0;
    let mut pixels = 0;
    std::thread::scope(|s| -> Result<()> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let stop_ref = &stop;
        let task = s.spawn(move || {
            stream(
                File::open(path)?,
                Some(File::open(path)?),
                repeats > 0,
                start,
                size,
                stop_ref,
                |f| tx.send(f).is_ok(),
            )
        });
        // 顺序参考每轮独立从同步点启动。实际管道只开一次，奇数个分段
        // 的视频回绕后首帧应由另一条线程交付；数量和时间戳也要匹配。
        let result = (0..=repeats).try_for_each(|pass| {
            single.run(if pass == 0 { start } else { 0. }, &stop, |end, yuv| {
                let (at, image) = rx
                    .recv_timeout(Duration::from_secs(10))
                    .expect("分段播放漏帧");
                assert_eq!(at, end);
                same(&image, &convert(yuv, size), count);
                count += 1;
                pixels += size[0] * size[1];
                true
            })
        });
        // 循环流只在主动取消后关闭，不能等待自然 EOF。
        if repeats > 0 {
            stop.store(true, Ordering::Relaxed);
        }
        let extra = (repeats == 0).then(|| rx.recv_timeout(Duration::from_secs(3)));
        drop(rx);
        task.join().unwrap()?;
        result?;
        assert!(matches!(
            extra,
            None | Some(Err(std::sync::mpsc::RecvTimeoutError::Disconnected))
        ));
        Ok(())
    })?;
    assert_eq!(count, want);
    println!(
        "uhd_parts start={start} repeats={repeats} frames={count} pixels={pixels} changed=0 timestamps=match"
    );
    Ok(())
}

#[test]
fn uhd_segment_reorder_and_cancel() -> Result<()> {
    let path = Path::new("examples/timing.mp4");
    compare_parts(path, 0., [160, 88], 21, 0)?;
    compare_parts(path, 0.08, [160, 88], 20, 0)?;
    compare_parts(path, 0.08, [160, 88], 20 + 3 * 21, 3)?;
    // 仅消费首帧后关闭接收端。下一路即使已经阻塞也要能正常退出。
    let mut count = 0;
    let cancel = AtomicBool::new(false);
    stream(
        File::open(path)?,
        Some(File::open(path)?),
        false,
        0.,
        [160, 88],
        &cancel,
        |_| {
            count += 1;
            false
        },
    )?;
    assert_eq!(count, 1);
    Ok(())
}

#[test]
fn uhd_parallel_movie() -> Result<()> {
    if std::env::var("BETTER_CUI_UHD_TEST").as_deref() != Ok("1") {
        return Ok(());
    }
    let path = Path::new("target/uhd-30.mp4");
    compare_parts(path, 0., [1920, 1080], 150, 0)?;
    compare_parts(path, 29. / 30., [1920, 1080], 121 + 2 * 150, 2)
}

/// 模拟变帧率素材长时间没有 UI 更新。重新绘制后应继续
/// 消费解码队列，在最后一张实际画面出现前绝不能进入停止或下一轮。
#[test]
fn uhd_clock_stall_reaches_tail() -> Result<()> {
    let path = Path::new("examples/timing.mp4");
    let (_, src) = crate::media::local(path)?;
    let ctx = egui::Context::default();
    let mut p = Player::new(Arc::new(src), 1920);
    p.looping = false;
    let start = Instant::now();
    while p.waiting {
        p.update(&ctx);
        ensure!(
            p.error.is_empty() && start.elapsed() < Duration::from_secs(5),
            "等待首帧失败"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut last = 0.;
    let mut count = 0;
    while p.playing {
        // 每次都把时钟推过结尾。播放器仍需先取完已经解出的实际画面。
        p.clock = Some(Instant::now() - Duration::from_secs(4));
        p.update(&ctx);
        ensure!(
            p.error.is_empty() && start.elapsed() < Duration::from_secs(6),
            "缓存等待未结束"
        );
        assert!(p.position() >= last);
        last = p.position();
        count += 1;
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut movie = Movie::open(File::open(path)?)?;
    let mut tail = None;
    movie.run(0., &AtomicBool::new(false), |_, frame| {
        tail = Some(original(frame, [320, 176]));
        true
    })?;
    same(p.frame.as_ref().unwrap(), &tail.unwrap(), 20);
    // 样片的画面在 2.49 秒结束，声音多出 10 ms，播放器需要保留完整尾音。
    assert_eq!(p.source.media.unwrap().seconds, 2.49);
    assert_eq!(last, 2.50);
    println!("uhd_stall updates={count} tail=match stopped=1");
    Ok(())
}

#[test]
fn uhd_paced_playback() -> Result<()> {
    if std::env::var("BETTER_CUI_UHD_TEST").as_deref() != Ok("1") {
        return Ok(());
    }
    let path = Path::new("target/uhd-30.mp4");
    let (_, src) = crate::media::local(path)?;
    let ctx = egui::Context::default();
    let mut p = Player::new(Arc::new(src), 1920);
    p.looping = false;
    let start = Instant::now();
    let mut first = None;
    while p.playing {
        p.update(&ctx);
        if !p.waiting && first.is_none() {
            first = Some(start.elapsed());
        }
        ensure!(
            p.error.is_empty() && start.elapsed() < Duration::from_secs(40),
            "4K 未到达片尾"
        );
        std::thread::sleep(Duration::from_millis(3));
    }
    let elapsed = start.elapsed();
    let mut movie = Movie::open(File::open(path)?)?;
    let mut tail = None;
    movie.run(149. / 30., &AtomicBool::new(false), |_, f| {
        tail = Some(original(f, [1920, 1080]));
        false
    })?;
    same(p.frame.as_ref().unwrap(), &tail.unwrap(), 149);
    assert_eq!(p.position(), 5.);
    println!(
        "uhd_paced first_ms={} elapsed_ms={} frames={} wait_ms={:.1} tail=match",
        first.unwrap().as_millis(),
        elapsed.as_millis(),
        p.frames,
        p.buffered * 1000.
    );
    Ok(())
}

/// 仅供显式运行的 Windows 解码器对照。FFmpeg 只提供独立的 CPU 像素基准，
/// 不参与播放器，也不把 24 GB 的原始帧写到磁盘。断言中断时同样回收管道。
#[cfg(all(windows, target_arch = "x86_64"))]
struct Reference {
    child: std::process::Child,
    bytes: Vec<u8>,
}

#[cfg(all(windows, target_arch = "x86_64"))]
impl Reference {
    fn open(path: &Path) -> Result<Self> {
        let child = std::process::Command::new("ffmpeg")
            .args([
                "-nostdin", "-v", "error", "-hwaccel", "none", "-threads", "4", "-i",
            ])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-an",
                "-fps_mode",
                "passthrough",
                "-pix_fmt",
                "yuv420p",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        Ok(Self {
            child,
            bytes: vec![0; 3840 * 2160 * 3 / 2],
        })
    }
    fn next(&mut self) -> Result<ColorImage> {
        self.child
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut self.bytes)?;
        self.scaled([1920, 1080])
    }
    fn scaled(&self, size: [usize; 2]) -> Result<ColorImage> {
        let (y, uv) = self.bytes.split_at(3840 * 2160);
        let (u, v) = uv.split_at(1920 * 1080);
        reduce::planar([3840, 2160], [y, u, v], [3840, 1920, 1920], size).context("需要 AVX2")
    }
    fn finish(&mut self) -> Result<()> {
        ensure!(
            self.child.stdout.as_mut().unwrap().read(&mut [0])? == 0,
            "基准多出画面"
        );
        ensure!(self.child.wait()?.success(), "FFmpeg 软件解码失败");
        Ok(())
    }
}
#[cfg(all(windows, target_arch = "x86_64"))]
impl Drop for Reference {
    fn drop(&mut self) {
        self.child.stdout.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// type=1 仅表示非 IDR 切片，是否可丢弃还要逐片检查 nal_ref_idc。
#[test]
fn seek_disposable_requires_all_slices_and_complete_prefixes() {
    assert!(AnnexB::disposable(&[2, 1, 80, 2, 1, 90], 1));
    assert!(AnnexB::disposable(&[0, 0, 0, 2, 1, 80], 4));
    for bytes in [
        &[][..],
        &[0],
        &[0, 0],
        &[0, 2, 1],
        &[0, 2, 1, 80, 0],
        &[0, 2, 0x21, 90],
        &[0, 2, 1, 80, 0, 2, 0x41, 90],
        &[0, 2, 0x65, 80],
        &[0, 2, 6, 80],
        &[0, 2, 0x81, 80],
    ] {
        assert!(!AnnexB::disposable(bytes, 2), "{bytes:?}");
    }
}

/// 独立从头解码后枚举每一个起播位置，并比对该位置到片尾的整段画面。
/// 顺序基准从 0 开始，正常显示的包不能被跳过。小画面允许完整保存参考像素。
#[test]
#[ignore = "由 scripts/compat/seek_matrix.py 生成带 B 帧重排的长同步段"]
fn seek_every_suffix() -> Result<()> {
    let folder = std::env::var_os("BETTER_CUI_SEEK_MATRIX").context("缺少定位样例")?;
    for name in ["pyramid", "flat", "slices", "variable", "plain"] {
        let path = Path::new(&folder).join(format!("{name}.mp4"));
        let mut m = Movie::open(File::open(path)?)?;
        ensure!(m.info.size == [192, 96] && m.count == 96);
        assert_eq!(m.info.variable, name == "variable");
        let cancel = AtomicBool::new(false);
        let mut refs = vec![];
        m.run(0., &cancel, |end, yuv| {
            for factor in [2, 3, 6, 8] {
                let size = [192 / factor, 96 / factor];
                let actual = convert(yuv, size);
                same(&actual, &original(yuv, size), refs.len());
            }
            refs.push((end, original(yuv, [192, 96])));
            true
        })?;
        assert_eq!(refs.len(), 96);
        let mut compared = 0;
        let mut eligible = 0;
        let nal = AnnexB::new(&m.reader.tracks()[&m.id])?.length;
        for i in 0..96 {
            let at = m.times.starts[i];
            let (start, anchor) = m.times.seek(at);
            for n in (anchor + 1)..m.times.packets_before(start.saturating_sub(16)) {
                let packet = m.reader.read_sample(m.id, n as u32 + 1)?.unwrap();
                if !packet.is_sync && AnnexB::disposable(&packet.bytes, nal) {
                    eligible += 1;
                }
            }
            let mut rank = i;
            m.run(at, &cancel, |end, yuv| {
                let (expected, image) = &refs[rank];
                assert_eq!(end, *expected, "{name} seek={i} frame={rank}");
                same(&original(yuv, [192, 96]), image, rank);
                compared += 1;
                rank += 1;
                true
            })?;
            assert_eq!(rank, refs.len(), "{name} seek={i}");
        }
        assert_eq!(eligible == 0, name == "plain");
        assert_eq!(compared, 4656);
        println!(
            "seek_matrix case={name} positions=96 frames={compared} omitted={eligible} pixels=match"
        );
    }
    Ok(())
}

/// 用相同文件、解码器、缩放路径分别从同步点完整解码和直接定位。
/// 每次重新创建解码器，顺序基准也只对目标帧做缩放，避免把少做 RGB 转换算进提升。
#[test]
#[ignore = "需要 64 秒 4K 长 GOP 测试片"]
fn seek_preroll_cost() -> Result<()> {
    let path = std::env::var_os("BETTER_CUI_LONG_VIDEO").context("缺少长片")?;
    let mut m = Movie::open(File::open(path)?)?;
    ensure!(m.count == 1920 && m.info.size == [3840, 2160] && m.times.preroll == 0);
    for rank in [119, 1799, 1919] {
        let target = m.times.starts[rank];
        let (_, first) = m.times.seek(target);
        assert_eq!(rank - first, 119);
        let anchor = m.times.starts[first];
        let mut decode = |at| -> Result<_> {
            let start = Instant::now();
            let mut result = None;
            m.run(at, &AtomicBool::new(false), |end, frame| {
                if end <= target {
                    return true;
                }
                result = Some(convert(frame, [1920, 1080]));
                false
            })?;
            Ok((result.context("缺少目标帧")?, start.elapsed().as_millis()))
        };
        let (reference, before) = decode(anchor)?;
        let (image, after) = decode(target)?;
        same(&image, &reference, rank);
        println!("seek_preroll frame={rank} full_ms={before} selective_ms={after} pixels=match");
    }
    Ok(())
}

/// 从头顺序解码作为独立于随机定位的基准。样片生成参数见 docs/long-playback.md。
/// 有意跨过一分钟附近的关键帧，同时覆盖首尾与仍在解码时被取消的请求。
#[test]
#[ignore = "需要 BETTER_CUI_LONG_VIDEO 指向 64 秒 4K 长 GOP 样片"]
fn long_gop_pause_seek() -> Result<()> {
    let filename = std::env::var_os("BETTER_CUI_LONG_VIDEO").context("缺少长片路径")?;
    let path = Path::new(&filename);
    let mut movie = Movie::open(File::open(path)?)?;
    ensure!(
        movie.info.size == [3840, 2160]
            && movie.count == 1920
            && (movie.info.seconds - 64.).abs() < 1e-6
            && !movie.info.has_audio()
            && !movie.info.variable,
        "长片参数不符"
    );
    let ranks = [0usize, 119, 1799, 1800, 1801, 1919];
    let sizes = [[1280, 720], [640, 360], [480, 270]];
    let mut smaller = Vec::new();
    let mut refs = std::collections::BTreeMap::new();
    let mut n = 0;
    // 同一线程组只保留一张排队的对照图。要求系统路径时逐帧断言来源，
    // 即使在片尾前悄悄退回 OpenH264，也不能算作两种解码器对照通过。
    let require_mf = std::env::var("BETTER_CUI_REQUIRE_MF").as_deref() == Ok("1");
    let pixels = 1920_u64 * 1080;
    #[cfg(all(windows, target_arch = "x86_64"))]
    let mut independent = system::supported(&movie, [1920, 1080])
        .then(|| Reference::open(path))
        .transpose()?;
    #[cfg(all(windows, target_arch = "x86_64"))]
    let mut different = 0u64;
    std::thread::scope(|s| -> Result<()> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let task = s.spawn(move || {
            play(
                File::open(path)?,
                Some(File::open(path)?),
                false,
                0.,
                [1920, 1080],
                &AtomicBool::new(false),
                |f| tx.send(f).is_ok(),
            )
        });
        let result = movie.run(0., &AtomicBool::new(false), |end, frame| {
            let (at, image, backend) = rx
                .recv_timeout(Duration::from_secs(30))
                .expect("对照路径漏帧");
            if require_mf {
                assert_eq!(backend, "in_process_mf_cpu");
            }
            assert_eq!(at, end);
            assert!((end - (n + 1) as f64 / 30.).abs() < 1e-8);
            let reference = if ranks.contains(&n) {
                original(frame, [1920, 1080])
            } else {
                convert(frame, [1920, 1080])
            };
            // 三种工作区预览在长同步段末尾共用第 119 帧。先逐像素核对
            // AVX2 与 RGB 通用缩放，再按实际解码器选择参考像素。
            if n == 119 {
                for size in sizes {
                    let expected = original(frame, size);
                    same(&convert(frame, size), &expected, n);
                    smaller.push(expected);
                }
            }
            // 两种解码器存在可复现的整数舍入差异。沿用 OpenH264 的独立基准，
            // 对系统路径额外读取 FFmpeg 的原始 I420。每条路径均要求逐像素全等。
            #[cfg(all(windows, target_arch = "x86_64"))]
            let reference = if let Some(stream) = &mut independent {
                let ff = stream.next().expect("缺少独立基准帧");
                if n == 119 && backend == "in_process_mf_cpu" {
                    for (image, size) in smaller.iter_mut().zip(sizes) {
                        *image = stream.scaled(size).expect("缺少目标分辨率");
                    }
                }
                different += reference
                    .pixels()
                    .iter()
                    .zip(ff.pixels())
                    .filter(|(x, y)| x != y)
                    .count() as u64;
                if backend == "in_process_mf_cpu" {
                    ff
                } else {
                    reference
                }
            } else {
                reference
            };
            same(&image, &reference, n);
            if ranks.contains(&n) {
                refs.insert(n, reference);
            }
            n += 1;
            true
        });
        let extra = rx.recv_timeout(Duration::from_secs(5));
        drop(rx);
        task.join().unwrap()?;
        result?;
        assert!(matches!(
            extra,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
        Ok(())
    })?;
    assert_eq!(n, 1920);
    #[cfg(all(windows, target_arch = "x86_64"))]
    if let Some(stream) = &mut independent {
        stream.finish()?;
        println!("reference=ffmpeg_cpu_i420 openh264_different_pixels={different}");
    }
    println!(
        "long_compare required_mf={require_mf} frames={n} pixels={} changed=0 timestamps=match",
        pixels * n as u64
    );
    assert_eq!(smaller.len(), sizes.len());
    for (expected, size) in smaller.into_iter().zip(sizes) {
        let begin = Instant::now();
        let mut result = None;
        play(
            File::open(path)?,
            None,
            false,
            movie.times.starts[119],
            size,
            &AtomicBool::new(false),
            |f| {
                result = Some(f);
                false
            },
        )?;
        let (end, image, name) = result.context("预览定位未返回")?;
        assert_eq!(end, movie.times.starts[120]);
        if require_mf {
            assert_eq!(name, "in_process_mf_cpu");
        }
        same(&image, &expected, 119);
        println!(
            "workspace_seek width={} backend={name} frame=119 elapsed_ms={} pixels=match",
            size[0],
            begin.elapsed().as_millis()
        );
    }
    drop(movie);
    let (_, source) = crate::media::local(path)?;
    let tmp = source.path.to_path_buf();
    let mut p = Player::new(Arc::new(source), 1920);
    let ctx = egui::Context::default();
    let check = |p: &mut Player, rank: usize| -> Result<()> {
        let begin = Instant::now();
        loop {
            p.update(&ctx);
            ensure!(p.error.is_empty(), "{}", p.error);
            if !p.waiting {
                break;
            }
            ensure!(
                begin.elapsed() < Duration::from_secs(30),
                "定位帧 {rank} 超时"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(p.frame_index(), Some(rank));
        if require_mf {
            assert_eq!(p.backend, "in_process_mf_cpu");
        }
        same(p.frame.as_ref().unwrap(), &refs[&rank], rank);
        assert_eq!(p.decoder.is_some(), p.playing);
        println!(
            "long_seek frame={rank} playing={} elapsed_ms={} pixels=match",
            p.playing,
            begin.elapsed().as_millis()
        );
        Ok(())
    };
    p.toggle();
    for rank in [1919, 0, 119, 1801, 1799, 1800] {
        // 启动一次真实的预滚，再立即改定位，迟到的画面不能进入新管道。
        p.seek(3.96);
        p.update(&ctx);
        ensure!(p.error.is_empty(), "{}", p.error);
        p.seek(if rank == 1919 { 64. } else { rank as f64 / 30. });
        check(&mut p, rank)?;
    }
    p.toggle();
    check(&mut p, 1800)?;
    let frozen = p.frame.as_ref().unwrap().clone();
    p.at = p.source.frame_starts[1801];
    p.toggle();
    assert!(p.decoder.is_none() && Arc::ptr_eq(&frozen, p.frame.as_ref().unwrap()));
    assert_eq!(p.frame_index(), Some(1800));
    p.step_frame(true);
    check(&mut p, 1801)?;
    drop(p);
    let begin = Instant::now();
    while tmp.try_exists()? {
        ensure!(
            begin.elapsed() < Duration::from_secs(3),
            "关闭预览后临时视频残留"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    println!(
        "long_gop frames={n} references={} stalled_step=match temporary_file=released",
        refs.len()
    );
    Ok(())
}

/// 在小尺寸片上强制测试同一条系统路径，包含最后 10 毫秒、回绕和 B 帧重排。
/// 生产中短片使用 OpenH264，因此这里直接进入变换，缺少媒体组件时显式报错。
#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
#[ignore = "需要 Windows 媒体组件和 AVX2"]
fn system_vfr_loop_and_cancel() -> Result<()> {
    let path = Path::new("examples/timing.mp4");
    let mut movie = Movie::open(File::open(path)?)?;
    let mut refs = vec![];
    let cancel = AtomicBool::new(false);
    movie.run(0., &cancel, |end, frame| {
        refs.push((end, original(frame, [160, 88])));
        true
    })?;
    assert_eq!(refs.len(), 21);
    let mut count = 0;
    let mut resume = 2.48;
    system::play(
        &mut movie,
        true,
        &mut resume,
        [160, 88],
        &cancel,
        |end, frame| {
            let i = (count + 20) % 21;
            assert_eq!(end, refs[i].0);
            same(&frame, &refs[i].1, i);
            count += 1;
            if count == 43 {
                cancel.store(true, Ordering::Relaxed);
            }
            true
        },
    )?;
    assert_eq!(count, 43);
    println!("system_vfr frames={count} timestamps=match pixels=match cancelled=true");
    Ok(())
}

/// 不经过生产路径的分辨率门槛或 OpenH264 回退。用系统解码器的完整顺播
/// 对照每一个起点到片尾的 RGBA 与显示边界，包含首个 GOP 和同步点之后。
#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
#[ignore = "使用 seek_matrix.py --mf 生成的本地样片"]
fn system_seek_matrix() -> Result<()> {
    let folder = std::env::var_os("BETTER_CUI_SEEK_MATRIX").context("缺少定位样例")?;
    let size = [96, 48];
    let cancel = AtomicBool::new(false);
    for name in ["pyramid", "flat", "slices", "variable", "plain"] {
        let path = Path::new(&folder).join(format!("{name}.mp4"));
        let mut movie = Movie::open(File::open(path)?)?;
        ensure!(movie.info.size == [192, 96] && movie.count == 96);
        let mut refs = Vec::new();
        let mut at = 0.;
        let omitted = system::decode(
            &mut movie,
            false,
            &mut at,
            size,
            &cancel,
            false,
            |end, image| {
                refs.push((end, image));
                true
            },
        )?;
        ensure!(omitted == 0 && refs.len() == 96);
        let mut total = 0;
        let mut compared = 0;
        for i in 0..refs.len() {
            let mut rank = i;
            let mut at = movie.times.starts[i];
            let skipped = system::decode(
                &mut movie,
                false,
                &mut at,
                size,
                &cancel,
                true,
                |end, image| {
                    let (expected, original) = &refs[rank];
                    assert_eq!(end, *expected, "{name} seek={i} frame={rank}");
                    same(&image, original, rank);
                    rank += 1;
                    true
                },
            )?;
            assert_eq!(rank, refs.len());
            if i % 48 <= 16 {
                assert_eq!(skipped, 0, "{name} seek={i}");
            }
            total += skipped;
            compared += rank - i;
        }
        assert_eq!(total == 0, name == "plain");
        assert_eq!(compared, 4656);
        println!(
            "mf_matrix case={name} positions=96 frames={compared} omitted={total} pixels=match"
        );
    }
    Ok(())
}

/// 两条路径只对目标图转换一次颜色，每次重建相同的系统软解码器。交替先后
/// 顺序，避免把第一次读文件或初始化媒体组件的成本都计到对照组。
#[cfg(all(windows, target_arch = "x86_64", feature = "metrics"))]
#[test]
#[ignore = "使用 mux_sync.py 的 4K 长 GOP 成片"]
fn system_seek_cost() -> Result<()> {
    let path = std::env::var_os("BETTER_CUI_DEVICE_MUX").context("缺少混流测试片")?;
    let mut movie = Movie::open(File::open(path)?)?;
    let size = [1920, 1080];
    ensure!(
        movie.info.size == [3840, 2160] && movie.count == 1500 && system::supported(&movie, size)
    );
    let cancel = AtomicBool::new(false);
    let mut meter = crate::metrics::Meter::new()?;
    let mut costs = [Vec::new(), Vec::new()];
    let mut total = 0;
    // 12 个长 GOP 各取其最后一帧，最后一对紧邻一分钟的边界。
    for group in 0..12 {
        let rank = group * 120 + 119;
        let start = movie.times.starts[rank];
        let end = movie.times.starts[rank + 1];
        assert_eq!(movie.times.seek(start), (rank, rank - 119));
        let mut reference = None;
        for trim in [group % 2 != 0, group % 2 == 0] {
            let mut at = start;
            let mut frame = None;
            meter.sample()?;
            let begin = Instant::now();
            let omitted = system::decode(
                &mut movie,
                false,
                &mut at,
                size,
                &cancel,
                trim,
                |until, image| {
                    assert_eq!(end, until);
                    frame = Some(image);
                    false
                },
            )?;
            let ms = begin.elapsed().as_secs_f64() * 1000.;
            meter.sample()?;
            assert_eq!(omitted > 0, trim);
            total += omitted;
            costs[usize::from(trim)].push(ms);
            let image = frame.context("没有交付目标画面")?;
            if let Some(original) = &reference {
                same(&image, original, rank);
            } else {
                reference = Some(image);
            }
        }
        println!(
            "mf_seek frame={rank} full_ms={:.2} trimmed_ms={:.2} pixels=match",
            costs[0][group], costs[1][group]
        );
    }
    meter.report()?;
    let median = costs.map(|mut times| {
        times.sort_by(f64::total_cmp);
        (times[5] + times[6]) / 2.
    });
    println!(
        "mf_seek_pairs=12 omitted={total} full_median_ms={:.2} trimmed_median_ms={:.2}",
        median[0], median[1]
    );
    Ok(())
}
