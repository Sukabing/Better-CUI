//! 测试片由 scripts/compat/vfr.py 生成，格子编码帧号，橙色条和 PCM 脉冲独立校验同步。
//! 不打开系统音频设备。即使存在兼容工具也要求走进程内视频及 AAC 解码器。
use super::*;
use std::{fs::File, path::PathBuf, thread};

const PTS: [u32; 21] = [
    0, 7, 30, 34, 46, 72, 78, 95, 100, 109, 130, 148, 165, 194, 200, 204, 207, 211, 224, 239, 248,
];
fn fixture(which: &str) -> PathBuf {
    let name = match which {
        "reorder" => "examples/timing.mp4",
        "plain" => "scripts/compat/timing-plain.mp4",
        _ => "scripts/compat/timing-lag.mp4",
    };
    Path::new(env!("CARGO_MANIFEST_DIR")).join(name)
}
fn load(which: &str) -> Result<Arc<Original>> {
    let (_, src) = read("timing.mp4", File::open(fixture(which))?)?;
    let info = src.media.unwrap();
    assert!(info.codec == Codec::OpenH264 && info.variable && info.has_audio());
    assert_eq!(src.frame_starts.len(), PTS.len());
    for (&actual, expected) in src.frame_starts.iter().zip(PTS) {
        assert!((actual - expected as f64 / 100.).abs() < 1e-9);
    }
    assert!((info.seconds - 2.49).abs() < 1e-9);
    Ok(Arc::new(src))
}
fn number(image: &ColorImage) -> usize {
    (0..5)
        .map(|i| usize::from(image[(46 + i * 44, 36)].r() > 140) << i)
        .sum()
}
fn fetch(p: &mut Player, ctx: &Context) -> usize {
    let deadline = Instant::now() + Duration::from_secs(3);
    while p.waiting {
        p.update(ctx);
        assert!(p.error.is_empty(), "{}", p.error);
        assert!(Instant::now() < deadline, "选帧超时");
        thread::sleep(Duration::from_millis(1));
    }
    number(p.frame.as_ref().unwrap())
}
#[test]
fn vfr_variable_durations_seek_step_and_short_tail() -> Result<()> {
    for which in ["plain", "reorder", "lag"] {
        check_seek(load(which)?, which)?;
    }
    Ok(())
}

/// 比对画面内的二进制帧号，原生 H.264 与外部轨道使用同一套预期。
fn check_seek(src: Arc<Original>, which: &str) -> Result<()> {
    let ctx = Context::default();
    let mut p = Player::new(src.clone(), 640);
    p.playing = false;
    // 特别验证同步帧两侧、长保持区间和尾帧；连续 seek 时旧线程不能覆盖最终选择。
    for (at, want) in [
        (1.64999, 11),
        (1.65, 12),
        (0.299, 1),
        (2.48, 20),
        (0., 0),
        (2.49, 20),
        (2.469, 19),
        (0.989, 7),
        (2.07, 16),
    ] {
        p.seek(at);
        assert_eq!(fetch(&mut p, &ctx), want, "{which} at {at}");
        assert!(p.decoder.is_none() && p.clock.is_none());
    }
    p.seek(1.5);
    p.seek(2.);
    p.seek(0.);
    assert_eq!(fetch(&mut p, &ctx), 0);
    for i in 1..PTS.len() {
        p.step_frame(true);
        assert_eq!(fetch(&mut p, &ctx), i, "{which} step {i}");
    }
    p.step_frame(true);
    assert_eq!(fetch(&mut p, &ctx), 20);
    for i in (0..20).rev() {
        p.step_frame(false);
        assert_eq!(fetch(&mut p, &ctx), i, "{which} back {i}");
    }
    let tail = (src.media.unwrap().seconds - src.frame_starts.last().unwrap()) * 1000.;
    println!("vfr_seek source={which} exact=21 seeks=9 steps=41 tail_ms={tail:.0}");
    Ok(())
}

#[test]
fn vfr_ordered_presentation_and_stalls() -> Result<()> {
    for which in ["plain", "reorder"] {
        check_stream(load(which)?, which)?;
    }
    Ok(())
}

fn check_stream(src: Arc<Original>, which: &str) -> Result<()> {
    let info = src.media.unwrap();
    let mut d = decode::Video::open(&src.path, info, &src.frame_starts, 0., 640, true, false)?;
    let mut flashes = vec![];
    for (i, &t) in src.frame_starts.iter().enumerate() {
        let deadline = Instant::now() + Duration::from_secs(3);
        let frame = loop {
            if let Some(frame) = d.poll(t)? {
                break frame;
            }
            assert!(Instant::now() < deadline && !d.done, "{which} {i}");
            thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(number(&frame), i, "{which} {t}");
        if frame[(80, 140)].r() > 180 {
            flashes.push(PTS[i])
        }
        let end = src.frame_starts.get(i + 1).copied().unwrap_or(info.seconds);
        assert!(d.poll(end - 1e-6)?.is_none());
    }
    assert_eq!(flashes, [30, 100, 165, 224]);
    // 模拟界面线程在一次重绘中跨过长短混合的多帧。
    let mut d = decode::Video::open(&src.path, info, &src.frame_starts, 0., 640, true, false)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(image) = d.poll(2.1)? {
            let i = number(&image);
            assert!(i <= 16);
            if i == 16 {
                break;
            }
        }
        assert!(Instant::now() < deadline && !d.done);
        thread::sleep(Duration::from_millis(1));
    }
    println!("vfr_stream source={which} order=match holds=21 flash_cs={flashes:?} catchup=16");
    Ok(())
}

fn pcm(src: &Original, start: f64, rate: u32) -> Result<Vec<f32>> {
    let rx = test_pcm(&src.path, start, rate, 2)?;
    let mut out = vec![];
    while let Ok(bytes) = rx.recv_timeout(Duration::from_secs(2)) {
        assert_eq!(bytes.len() % 8, 0);
        for frame in bytes.chunks_exact(8) {
            let l = f32::from_le_bytes(frame[..4].try_into()?);
            let r = f32::from_le_bytes(frame[4..].try_into()?);
            assert_eq!(l, r);
            out.push(l.abs());
        }
    }
    Ok(out)
}
#[test]
fn vfr_aac_offsets_and_seek() -> Result<()> {
    for (which, lag) in [("reorder", 0), ("lag", 8544 + 1024)] {
        let src = load(which)?;
        for rate in [48000u32, 44100] {
            for start in [0., 0.125, 0.982, 1.437, 2.223] {
                let wave = pcm(&src, start, rate)?;
                let mut peaks = Vec::new();
                for marker in [30, 100, 165, 224] {
                    let expected = ((marker as f64 * 0.01 + lag as f64 / 48000. - start)
                        * rate as f64)
                        .round() as i64;
                    if expected < 0 {
                        continue;
                    }
                    let Some(i) = wave
                        .iter()
                        .enumerate()
                        .skip(expected.saturating_sub(100).max(0) as usize)
                        .take(260)
                        .find_map(|(i, &v)| (v > 0.05).then_some(i))
                    else {
                        panic!(
                            "{which} missing pulse at {marker} after {start} length {}",
                            wave.len()
                        )
                    };
                    assert!(
                        (i as i64 - expected).abs() < 30,
                        "{which} rate={rate} start={start} pulse={marker} error={}",
                        i as i64 - expected
                    );
                    peaks.push(i);
                }
                if start == 0. {
                    let length = if lag == 0 { 2.5 } else { 2.7 };
                    assert!(
                        (wave.len() as f64 - length * rate as f64).abs() <= rate as f64 * 0.002,
                        "{which} {rate} len={}",
                        wave.len()
                    );
                    println!(
                        "vfr_pcm source={which} rate={rate} length={} onsets={peaks:?}",
                        wave.len()
                    );
                }
            }
        }
    }
    Ok(())
}

/// 从长保持区间接收真实控件事件。保留左右键供图库切换不同作品。
#[test]
fn vfr_keyboard_step_preserves_gallery_navigation() -> Result<()> {
    let ctx = Context::default();
    let mut player = Player::new(load("reorder")?, 640);
    player.seek(0.60);
    for (key, want) in [(Key::Period, 5), (Key::ArrowLeft, 5), (Key::Comma, 4)] {
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        ctx.run_ui(input, |ui| player.controls(ui))
            .textures_delta
            .clear();
        assert!(!player.playing);
        assert_eq!(fetch(&mut player, &ctx), want);
    }
    // 普通预览可定位尾音，逐帧仍只走真实的画面时间表。导演以画面时长为准。
    player.seek(2.49);
    assert_eq!(player.position(), 2.49);
    assert_eq!(fetch(&mut player, &ctx), 20);
    player.step_frame(true);
    assert_eq!(player.position(), 2.48);
    let mut timeline = Player::timeline(player.source.clone());
    timeline.seek(2.49);
    assert_eq!(timeline.position(), 2.48);
    Ok(())
}

/// 让消费端停在第一张图，单帧生产者仍应自行退出。再直接模拟尚未
/// 轮询就切换为连续播放，避免依赖线程调度碰巧赶上这个顺序。
#[test]
fn paused_seek_releases_and_resume_reopens_stream() -> Result<()> {
    let ctx = Context::default();
    let source = load("reorder")?;
    let mut p = Player::new(source, 640);
    p.toggle();
    p.seek(0.6);
    let open = || {
        decode::Video::open(
            &p.source.path,
            p.info,
            &p.source.frame_starts,
            0.6,
            640,
            false,
            true,
        )
    };
    let mut d = open()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut seen = vec![];
    while !d.done {
        if let Some(image) = d.poll(0.6)? {
            seen.push(number(&image));
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    while !d.done {
        if let Some(image) = d.poll(p.info.seconds)? {
            seen.push(number(&image));
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(seen, [4]);
    p.decoder = Some(open()?);
    p.toggle();
    assert!(p.playing && p.decoder.is_none() && p.clock.is_none());
    assert_eq!(fetch(&mut p, &ctx), 4);
    assert!(p.clock.is_some());
    let stream = p.decoder.as_mut().unwrap();
    let next = loop {
        if let Some(image) = stream.poll(0.72)? {
            break image;
        }
        assert!(!stream.done && Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(number(&next), 5);
    let held = p.frame.clone().unwrap();
    p.toggle();
    assert!(p.decoder.is_none() && p.clock.is_none());
    assert!(Arc::ptr_eq(&held, p.frame.as_ref().unwrap()));
    p.toggle();
    p.update(&ctx);
    assert_eq!(fetch(&mut p, &ctx), 4);
    println!("pause=retained single_frame=4 disconnected=true resume_pending=4,5 resume_paused=4");
    Ok(())
}

/// 使用确定的模拟提交时刻，独立验证长保持、短帧延误、循环间隔三个口径。
#[cfg(all(windows, feature = "metrics"))]
#[test]
fn cadence_uses_previous_hold_and_separates_loop() {
    let mut c = Cadence::default();
    let t = Instant::now();
    c.delivered(t, 0, 0.29, 0.);
    c.delivered(t + Duration::from_millis(290), 0, 0.03, 0.);
    assert_eq!(c.slow, 0);
    c.delivered(t + Duration::from_millis(340), 0, 0.04, 0.012);
    c.delivered(t + Duration::from_millis(740), 1, 0.07, 0.012);
    assert_eq!(c.slow, 1);
    assert!((c.max_overrun_ms - 20.).abs() < 1e-6);
    assert!((c.max_buffering_ms - 12.).abs() < 1e-6);
    assert!((c.loop_ms - 400.).abs() < 1e-6);
}

/// 显式运行才会调用本机 FFmpeg。把同一测试片交给兼容路径，
/// 即使已有进程内解码器，也覆盖子进程单帧上限和重新打开连续流。
#[test]
#[cfg(feature = "metrics")]
#[ignore = "requires local FFmpeg and ffprobe"]
fn external_pause_stops_after_one_frame() -> Result<()> {
    let path = std::env::var_os("BETTER_CUI_TEST_VP9")
        .map(PathBuf::from)
        .unwrap_or_else(|| fixture("reorder"));
    let (info, starts) = decode::Startup::Normal.probe(&path)?;
    for playing in [false, true] {
        // 每个模式单独验收，避免连续流的成功采样掩盖单帧子进程的缺测。
        // 在启动前枚举适配器，尽量覆盖仅存活几十毫秒的单帧进程。
        #[cfg(windows)]
        let (mut meter, mut observed) = (crate::metrics::Meter::new()?, false);
        #[cfg(windows)]
        {
            meter.prepare_decoder()?;
            // 提前完成 DXGI 首次读数，尤其是在驱动空闲后冷启动的机器上。
            // 这只计入前端，不代替子进程自己的完整样本。
            meter.sample()?;
        }
        let mut video = decode::Video::open(&path, info, &starts, 0., 640, playing, false)?;
        let mut count = 0;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !video.done {
            #[cfg(windows)]
            {
                // 先查短命的子进程。DXGI 首次查询可能阻塞到单帧解码器退出。
                if let Some(child) = video.child()? {
                    meter.sample_decoder(child, count == 0)?;
                    observed = true;
                }
                meter.sample()?;
            }
            // 一次只消费当前时间点，避免 poll 合并多张过期画面。
            let at = if starts.is_empty() {
                count as f64 / info.fps
            } else {
                starts.get(count).copied().unwrap_or(info.seconds)
            };
            if video.poll(at)?.is_some() {
                count += 1;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        if playing {
            assert!(count > 1);
            if !starts.is_empty() {
                assert_eq!(count, starts.len());
            }
        } else {
            assert_eq!(count, 1);
        }
        println!("external playing={playing} frames={count} closed=true");
        #[cfg(windows)]
        {
            ensure!(observed, "未能在解码器退出前采样");
            meter.report()?;
        }
    }
    Ok(())
}

/// 隐藏回放必须观察正式路径的同一张首帧。对照完成即释放两个临时副本，
/// 验证管道及其后台读端没有拖住文件。只接受明确指定的本地测试视频。
#[test]
#[cfg(all(windows, feature = "metrics"))]
#[ignore = "requires Windows hardware counters, FFmpeg and a WebM or MKV fixture"]
fn external_poster_matches_and_releases_files() -> Result<()> {
    let path = PathBuf::from(
        std::env::var_os("BETTER_CUI_TEST_VP9")
            .ok_or_else(|| anyhow::anyhow!("需要 BETTER_CUI_TEST_VP9"))?,
    );
    ensure!(
        !internal_only() && matches!(path.to_str().and_then(extension), Some("webm" | "mkv")),
        "请允许软件解码并提供测试 WebM 或 MKV"
    );
    let (expected, normal) = local(&path)?;
    let (actual, measured) = local_for_replay(&path)?;
    assert!(expected.resolution() == actual.resolution() && expected.pixels() == actual.pixels());
    assert_eq!(normal.size, measured.size);
    for source in [normal, measured] {
        let cached = source.path.to_path_buf();
        assert!(cached.is_file() && cached != path);
        drop(source);
        assert!(!cached.try_exists()?);
    }
    assert!(path.is_file());
    println!(
        "poster_pixels={} match=true temp_files_released=2",
        actual.pixels().len()
    );
    Ok(())
}

/// 仅使用 film.py 从带编号的项目测试片生成的两种容器。WebM 标称 100 fps，
/// MKV 则带有解码顺序不同的 B 帧。两者都要显示原始的 21 张画面。
#[test]
#[ignore = "requires FFmpeg and the two film.py --ebml timing fixtures"]
fn external_vfr_numbered_frames() -> Result<()> {
    ensure!(!internal_only(), "本测试需要允许 FFmpeg 软件解码");
    for (key, default, which) in [
        (
            "BETTER_CUI_TIMING_WEBM",
            "target/ebmlqa-both.webm",
            "vp9-webm",
        ),
        ("BETTER_CUI_TIMING_MKV", "target/ebmlqa-api.mkv", "h264-mkv"),
    ] {
        let path = std::env::var_os(key).map_or_else(|| PathBuf::from(default), PathBuf::from);
        let (poster, src) = local(&path)?;
        assert_eq!(number(&poster), 0);
        let info = src.media.unwrap();
        assert!(info.codec == Codec::Ffmpeg && info.variable);
        assert_eq!(src.frame_starts.len(), PTS.len());
        for (&t, stamp) in src.frame_starts.iter().zip(PTS) {
            assert!((t - stamp as f64 / 100.).abs() < 1e-9);
        }
        let src = Arc::new(src);
        check_seek(src.clone(), which)?;
        check_stream(src.clone(), which)?;
        // 与 Edge 对照使用同一批保持区间的中点。错误或相互重叠的包时长
        // 不应使下一张画面已开始之后的跳转仍停留在上一帧。
        let ctx = Context::default();
        let mut paused = Player::new(src.clone(), 640);
        paused.playing = false;
        for (i, &start) in src.frame_starts.iter().enumerate() {
            let end = src.frame_starts.get(i + 1).copied().unwrap_or(info.seconds);
            paused.seek((start + end) / 2.);
            assert_eq!(fetch(&mut paused, &ctx), i, "{which} midpoint {i}");
        }
        println!("vfr_midpoint source={which} seeks=21 order=match");
        // 恢复播放必须先显示整个 [1.65, 1.94) 区间内的第 12 帧，
        // 再在原本的 1.94 秒切换，不能从恢复点再保持完整 290 ms。
        let mut d = decode::Video::open(&src.path, info, &src.frame_starts, 1.9, 640, true, false)?;
        for (at, expected) in [(1.9, 12), (1.94, 13), (2.0, 14)] {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if let Some(frame) = d.poll(at)? {
                    assert_eq!(number(&frame), expected);
                    break;
                }
                assert!(!d.done && Instant::now() < deadline);
                thread::sleep(Duration::from_millis(1));
            }
        }
        println!(
            "vfr_resume source={which} first_hold_ms=40 average_fps={:.3}",
            info.fps
        );
    }
    Ok(())
}

/// 强制时钟先达到下一帧，生产线程还没有把该帧交给界面。直接设置
/// 时间边界可以稳定复现低帧率时的暂停，不需要依赖操作系统何时调度线程。
#[test]
fn stalled_visible_frame_transport() -> Result<()> {
    let ctx = Context::default();
    let src = load("reorder")?;
    let stalled = || -> Result<Player> {
        let mut player = Player::new(src.clone(), 640);
        player.seek(0.60);
        assert_eq!(fetch(&mut player, &ctx), 4);
        player.at = src.frame_starts[5];
        Ok(player)
    };
    for pause in [false, true] {
        for forward in [true, false] {
            let mut player = stalled()?;
            if pause {
                player.toggle();
                assert!(player.decoder.is_none());
            }
            player.step_frame(forward);
            assert_eq!(
                fetch(&mut player, &ctx),
                if forward { 5 } else { 3 },
                "pause={pause} forward={forward}"
            );
        }
    }
    let mut pending = stalled()?;
    pending.at = src.frame_starts[7];
    assert_eq!(pending.frame_index(), Some(4));
    pending.step_frame(true);
    pending.step_frame(true);
    assert_eq!(pending.frame_index(), Some(6));
    assert_eq!(fetch(&mut pending, &ctx), 6);

    let mut normal = stalled()?;
    normal.at = 0.60;
    normal.toggle();
    assert_eq!(normal.position(), 0.60);

    let mut player = stalled()?;
    let image = player.frame.clone().unwrap();
    player.toggle();
    assert!(Arc::ptr_eq(&image, player.frame.as_ref().unwrap()));
    player.toggle();
    player.update(&ctx);
    assert_eq!(fetch(&mut player, &ctx), 4);
    Ok(())
}

/// 同一条带 AAC 的合成片在普通查看器中静音循环，在任务弹层只取第一帧。
/// 从启动到暂停定位均不能分配声卡或解码预读队列。
#[test]
fn history_video_waits_for_playback() -> Result<()> {
    let ctx = Context::default();
    let source = load("reorder")?;
    let preview = Player::new(source.clone(), 640);
    assert!(preview.playing && preview.looping && preview.muted);
    let mut player = Player::job_result(source, 640);
    assert!(!player.playing && !player.looping && !player.muted && player.job_controls);
    assert_eq!(player.gain_percent(), 100);
    player.set_muted(true);
    player.set_volume(37);
    assert!(player.muted && player.gain_percent() == 37);
    assert_eq!(fetch(&mut player, &ctx), 0);
    player.seek(1.65);
    assert_eq!(fetch(&mut player, &ctx), 12);
    player.update(&ctx);
    assert!(!player.playing && player.position() == 1.65);
    assert!(player.audio.is_none() && player.audio_worker.is_none() && player.clock.is_none());
    assert!(player.decoder.is_none());
    Ok(())
}

/// 与 history_video_reference.py 的四个 URL 和翻页顺序一致。双轨专项
/// 再以真实混流片复用此流程，确保选中轨道和其他参数一起跨重新下载恢复。
pub(super) fn replay_history_video(path: &Path, track: usize) -> Result<()> {
    use crate::gallery::history::History;
    use egui::{Event, Modifiers};
    let ctx = Context::default();
    let press = |key| {
        [true, false]
            .map(|pressed| Event::Key {
                key,
                pressed,
                physical_key: None,
                repeat: false,
                modifiers: Modifiers::NONE,
            })
            .to_vec()
    };
    let page = |viewer: &mut History, key: Option<Key>, expected: usize| -> Result<()> {
        let previous = viewer
            .gallery
            .player
            .as_ref()
            .map(|p| p.source.path.to_path_buf());
        let mut events = key.map(press).unwrap_or_default();
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let (index, saved) =
                viewer.test_video_frame(&ctx, path, std::mem::take(&mut events))?;
            assert_eq!(index, expected);
            if let Some(p) = viewer.gallery.player.as_ref() {
                assert!(p.error.is_empty(), "{}", p.error);
                assert!(saved <= 2 && !p.playing && p.audio.is_none() && p.audio_worker.is_none());
                if p.frame.is_some() && !p.waiting {
                    assert!(p.decoder.is_none());
                    if let Some(old) = &previous {
                        assert_ne!(p.source.path.as_os_str(), old.as_os_str());
                        assert!(!old.exists(), "翻页后仍持有原件");
                    }
                    break;
                }
            }
            assert!(Instant::now() < deadline, "等待任务帧超时");
            thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    };
    let mark = |viewer: &mut History| {
        let p = viewer.gallery.player.as_mut().unwrap();
        p.seek(0.75);
        p.select_track(track);
        p.set_volume(37);
        p.set_muted(true);
        p.set_speed(Speed::Double);
        assert_eq!(p.track, track);
    };
    let verify = |viewer: &History, marked: bool| {
        let p = viewer.gallery.player.as_ref().unwrap();
        assert_eq!(
            (p.position(), p.muted, p.gain_percent(), p.speed, p.track),
            if marked {
                (0.75, true, 37, Speed::Double, track)
            } else {
                (0., false, 100, Speed::Normal, 0)
            }
        );
        assert!(!p.looping && p.origin == p.position());
    };
    let mut view = History::test_video_pages(&ctx, &[0, 1, 2, 3]);
    page(&mut view, None, 0)?;
    verify(&view, false);
    mark(&mut view);
    for i in [1, 2] {
        page(&mut view, Some(Key::ArrowRight), i)?;
        verify(&view, false);
    }
    page(&mut view, Some(Key::ArrowLeft), 1)?;
    page(&mut view, Some(Key::ArrowLeft), 0)?;
    verify(&view, true);
    for i in [1, 2, 3, 0] {
        page(&mut view, Some(Key::ArrowRight), i)?;
    }
    verify(&view, false);
    mark(&mut view);
    page(&mut view, Some(Key::ArrowRight), 1)?;
    let (_, saved) = view.test_video_frame(&ctx, path, press(Key::Escape))?;
    assert!(saved == 0 && !view.gallery.opened && view.gallery.player.is_none());

    let mut view = History::test_video_pages(&ctx, &[0, 0]);
    page(&mut view, None, 0)?;
    verify(&view, false);
    mark(&mut view);
    // 模拟正在播放时翻页。进入下一项前不调用 update，且旧播放器保持静音。
    view.gallery.player.as_mut().unwrap().toggle();
    page(&mut view, Some(Key::ArrowRight), 1)?;
    verify(&view, true);
    Ok(())
}

#[test]
fn history_video_keep_alive_navigation() -> Result<()> {
    replay_history_video(&fixture("reorder"), 0)
}

#[test]
fn speed_volume_mute_and_clock_handoff() -> Result<()> {
    let mut p = Player::new(load("plain")?, 640);
    assert!(p.muted && p.volume == 10);
    p.set_volume(0);
    assert!(p.muted);
    p.set_volume(2);
    assert!(!p.muted);
    p.set_volume(0);
    assert!(!p.muted);
    p.set_muted(true);
    p.set_volume(11);
    assert!(!p.muted && p.volume == 10);
    p.set_muted(true);
    for speed in [Speed::Half, Speed::Double, Speed::Normal] {
        p.seek(0.25);
        p.set_speed(speed);
        let start = Instant::now();
        p.clock = Some(start);
        let wall = start + Duration::from_secs(3);
        p.advance_clock(wall, Some((0.125, false)));
        assert_eq!(p.at, 0.25 + 0.125 * speed.factor());
        p.advance_clock(wall, Some((0.25, true)));
        assert_eq!(p.at, 0.25 + 0.25 * speed.factor());
        p.advance_clock(wall + Duration::from_millis(250), None);
        assert_eq!(p.at, 0.25 + 0.50 * speed.factor());
        let at = p.at;
        p.set_speed(if speed == Speed::Normal {
            Speed::Half
        } else {
            Speed::Normal
        });
        assert!(p.clock.is_none() && p.origin == at && p.at == at);
    }
    Ok(())
}

#[test]
fn speed_transport_on_variable_video() -> Result<()> {
    let ctx = Context::default();
    let src = load("reorder")?;
    let mut p = Player::new(src, 640);
    p.seek(0.6);
    assert_eq!(fetch(&mut p, &ctx), 4);
    p.set_speed(Speed::Half);
    assert!(p.decoder.is_some() && p.clock.is_none() && p.at == 0.6);
    p.toggle();
    p.set_speed(Speed::Double);
    p.update(&ctx);
    assert!(!p.playing && p.clock.is_none() && p.at == 0.6);
    p.seek(1.65);
    assert_eq!(fetch(&mut p, &ctx), 12);
    p.toggle();
    p.update(&ctx);
    assert_eq!(fetch(&mut p, &ctx), 12);
    p.seek(2.48);
    assert_eq!(fetch(&mut p, &ctx), 20);
    p.clock = Some(Instant::now() - Duration::from_millis(10));
    p.update(&ctx);
    assert!(p.playing && p.loops == 1 && p.at == 0. && p.clock.is_none());
    assert_eq!(fetch(&mut p, &ctx), 0);
    assert_eq!(p.speed, Speed::Double);
    p.looping = false;
    p.seek(2.48);
    assert_eq!(fetch(&mut p, &ctx), 20);
    p.clock = Some(Instant::now() - Duration::from_millis(10));
    p.update(&ctx);
    assert!(!p.playing && p.loops == 1 && p.at == p.info.seconds && p.clock.is_none());
    p.toggle();
    assert_eq!(fetch(&mut p, &ctx), 0);
    Ok(())
}

#[test]
fn speed_aac_pulses_match_video_after_seek() -> Result<()> {
    let src = load("reorder")?;
    for rate in [44100, 48000] {
        for start in [0., 0.982] {
            for speed in [Speed::Half, Speed::Normal, Speed::Double] {
                let rx = test_pcm(&src.path, start, rate, 2)?;
                let mut samples = vec![];
                for block in speed.stream(rx, rate, 2) {
                    for frame in block.chunks_exact(8) {
                        samples.push(f32::from_le_bytes(frame[..4].try_into()?).abs());
                    }
                }
                let mut peaks = vec![];
                for (i, &x) in samples.iter().enumerate() {
                    if x > 0.05
                        && peaks
                            .last()
                            .is_none_or(|&last| i - last > rate as usize / 200)
                    {
                        peaks.push(i);
                    }
                }
                let times: Vec<_> = [0.30, 1.00, 1.65, 2.24]
                    .into_iter()
                    .filter(|&t| t >= start)
                    .collect();
                assert_eq!(
                    peaks.len(),
                    times.len(),
                    "{speed:?} rate={rate} start={start} peaks={peaks:?}"
                );
                for (i, t) in peaks.into_iter().zip(times) {
                    let actual = start + i as f64 * speed.factor() / f64::from(rate);
                    assert!(
                        (actual - t).abs() < 0.002,
                        "{speed:?} rate={rate} start={start} t={t} actual={actual}"
                    );
                }
            }
        }
    }
    Ok(())
}

/// 用实际绘制出的文本定位菜单并发送鼠标按下/松开，不依赖桌面和声卡。
#[test]
fn speed_menu_pointer_and_mute() -> Result<()> {
    use egui::{Event, Pos2, Rect, vec2};
    let ctx = Context::default();
    let mut p = Player::new(load("plain")?, 640);
    p.playing = false;
    let frame = |player: &mut Player, events| {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(820., 360.))),
            events,
            ..Default::default()
        };
        ctx.run_ui(raw, |ui| {
            ui.allocate_ui(vec2(810., 40.), |ui| player.controls(ui));
        })
    };
    let click = |player: &mut Player, label: &str| {
        frame(player, vec![]);
        let output = frame(player, vec![]);
        let pos = output
            .shapes
            .iter()
            .rev()
            .find_map(|shape| {
                if let egui::Shape::Text(t) = &shape.shape
                    && t.galley.text() == label
                {
                    let center = t.pos + t.galley.size() * 0.5;
                    return shape.clip_rect.contains(center).then_some(center);
                }
                None
            })
            .unwrap_or_else(|| panic!("找不到播放器控件 {label}"));
        for pressed in [true, false] {
            frame(
                player,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    };
    click(&mut p, "开启声音");
    assert!(!p.muted);
    click(&mut p, "静音");
    assert!(p.muted);
    for expected in [Speed::Half, Speed::Double, Speed::Normal] {
        let current = p.speed.label();
        click(&mut p, current);
        click(&mut p, expected.label());
        assert_eq!(p.speed, expected);
    }
    click(&mut p, "循环");
    assert!(!p.looping && !p.playing);
    Ok(())
}

/// 让主线程停在事件等待中。不能依赖定时轮询或鼠标移动才能看见新定位的帧。
#[test]
fn seek_wakes_window_when_frame_is_ready() -> Result<()> {
    let ctx = Context::default();
    for _ in 0..3 {
        let _ = ctx.run_ui(Default::default(), |_| {});
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let owner = thread::current().id();
    ctx.set_request_repaint_callback(move |event| {
        if thread::current().id() != owner && event.delay.is_zero() {
            let _ = tx.send(());
        }
    });
    let mut p = Player::new(load("reorder")?, 640);
    p.playing = false;
    p.seek(1.65);
    p.update(&ctx);
    rx.recv_timeout(Duration::from_secs(5))?;
    p.update(&ctx);
    assert_eq!(number(p.frame.as_ref().unwrap()), 12);
    assert!(!p.waiting && p.decoder.is_none() && p.audio.is_none());
    Ok(())
}

/// 倒拖时上一帧可能仍在解码。用实际色块辨别结果，避免只检查位置文字就放行。
#[test]
fn scrub_pointer_decodes_vfr_without_playing_or_reopening_same_frame() -> Result<()> {
    for clip in ["reorder", "plain", "lag"] {
        let mut p = Player::new(load(clip)?, 640);
        p.playing = false;
        let mouse = scrub::Pointer::new(&mut p);
        mouse.send(&mut p, 0.75, Some(true));
        assert!(p.scrub.is_some());
        mouse.send(&mut p, 0.3, None);
        assert!(p.scrub.as_ref().unwrap().pending());
        // 即使工作线程尚未启动，关闭播放器也应由主线程释放私有副本。
        assert_eq!(Arc::strong_count(&p.source), 1);
        for fraction in [0.3, 0.88, 0.12] {
            mouse.send(&mut p, fraction, None);
            let pos = p.position();
            assert!((pos / p.info.seconds - f64::from(fraction)).abs() < 0.025);
            let want = p.frame_index().unwrap();
            let until = Instant::now() + Duration::from_secs(4);
            while p.frame.as_deref().map(number) != Some(want) {
                assert!(
                    Instant::now() < until,
                    "拖动 {clip} 位置 {pos} 未取得第 {want} 帧"
                );
                mouse.send(&mut p, fraction, None);
                thread::sleep(Duration::from_millis(2));
            }
            let shown = p.frame.clone().unwrap();
            thread::sleep(Duration::from_millis(85));
            mouse.send(&mut p, fraction, None);
            assert!(Arc::ptr_eq(&shown, p.frame.as_ref().unwrap()) && p.decoder.is_none());
            assert!(p.clock.is_none() && p.audio.is_none() && p.scrub.is_some());
            assert_eq!(p.position(), pos);
        }
        mouse.send(&mut p, 0.9, None);
        mouse.send(&mut p, 0.9, Some(false));
        assert!(p.scrub.is_none() && !p.playing && p.decoder.is_none());
        let want = p.frame_index().unwrap();
        assert_eq!(fetch(&mut p, &mouse.ctx), want);
        assert_eq!(p.frames, 1);
    }
    Ok(())
}

/// 原版桌面查看器与画布的 loop 默认值不同，按住片尾和松手恢复的行为相同。
#[test]
fn scrub_to_end_matches_browser_pause_and_resume() -> Result<()> {
    let clip = load("reorder")?;
    for playing in [false, true] {
        for looping in [false, true] {
            let mut p = Player::new(clip.clone(), 640);
            p.playing = playing;
            p.looping = looping;
            let mouse = scrub::Pointer::new(&mut p);
            mouse.send(&mut p, 0.35, Some(true));
            let until = Instant::now() + Duration::from_secs(4);
            loop {
                mouse.send(&mut p, 1., None);
                if p.frame.as_deref().map(number) == Some(20) {
                    break;
                }
                assert!(Instant::now() < until, "按住片尾未看到最后一帧");
                thread::sleep(Duration::from_millis(2));
            }
            let last = p.frame.clone().unwrap();
            assert_eq!(p.position(), p.info.seconds);
            assert!(p.scrub.is_some() && p.clock.is_none());
            mouse.send(&mut p, 1., Some(false));
            assert!(p.scrub.is_none() && p.playing == playing && p.looping == looping);
            assert_eq!(p.position(), if playing { 0. } else { p.info.seconds });
            assert_eq!(fetch(&mut p, &mouse.ctx), if playing { 0 } else { 20 });
            if !playing {
                assert!(p.clock.is_none() && p.decoder.is_none());
                assert!(Arc::ptr_eq(&last, p.frame.as_ref().unwrap()));
                p.toggle();
                assert_eq!(p.position(), 0.);
            }
        }
    }
    Ok(())
}

/// 用十毫秒的末帧验证分界来自帧表。仅替换播放器看到的轨道信息，
/// 测试不打开声卡，也不需要外部容器生成器。
#[test]
fn scrub_last_picture_preserves_audio_until_media_end() -> Result<()> {
    let mut p = Player::new(load("reorder")?, 640);
    let ctx = Context::default();
    let commit = |p: &mut Player, at| {
        p.scrub_to(at, &ctx);
        p.finish_scrub(at);
        p.position()
    };
    for looping in [false, true] {
        p.looping = looping;
        p.info.tracks = Tracks::default();
        p.info.seconds = 2.49;
        assert_eq!(commit(&mut p, 2.479), 2.479);
        assert_eq!(commit(&mut p, 2.48), 0.);
        assert_eq!(commit(&mut p, 2.485), 0.);
        p.toggle();
        assert_eq!(commit(&mut p, 2.485), 2.485);
        p.toggle();
        p.info.tracks = Tracks::SINGLE;
        assert_eq!(commit(&mut p, 2.485), 2.485);
        assert_eq!(commit(&mut p, 2.49), 0.);
        p.info.tracks.end = 3.5;
        p.info.seconds = p.info.preview_seconds();
        assert_eq!(commit(&mut p, 2.49), 2.49);
        assert_eq!(commit(&mut p, 3.499), 3.499);
        assert_eq!(commit(&mut p, 3.5), 0.);
    }
    Ok(())
}

/// 与原版进度条对照使用同一视频码流。三个版本只增减无声 AAC，
/// 通过容器探测判断有无尾音，既不替换元数据也不打开声卡。
#[test]
#[ignore = "需要 scrub_reference.py 创建的隔离素材"]
fn scrub_reference_containers() -> Result<()> {
    let root = PathBuf::from(std::env::var_os("BETTER_CUI_SCRUB_FIXTURES").unwrap());
    let ctx = Context::default();
    for (file, duration, audio) in [
        ("silent.mp4", 3., false),
        ("equal.mp4", 3., true),
        ("long.mp4", 4., true),
    ] {
        let (_, clip) = local(&root.join(file))?;
        let mut p = Player::new(Arc::new(clip), 640);
        assert!(p.info.codec == Codec::OpenH264 && p.source.frame_starts.len() == 36);
        assert_eq!(p.info.has_audio(), audio);
        assert!((p.info.seconds - duration).abs() < 1e-6);
        for looping in [false, true] {
            for playing in [false, true] {
                p.looping = looping;
                p.playing = playing;
                for at in [34.5 / 12., 35.5 / 12., duration - 0.005, duration] {
                    p.scrub_to(at, &ctx);
                    let before = p.frame.clone();
                    let until = Instant::now() + Duration::from_secs(5);
                    while p
                        .frame
                        .as_ref()
                        .is_none_or(|f| before.as_ref().is_some_and(|b| Arc::ptr_eq(f, b)))
                    {
                        p.update(&ctx);
                        assert!(Instant::now() < until, "拖动解码超时 {file} {at}");
                        thread::sleep(Duration::from_millis(2));
                    }
                    assert!(p.audio.is_none() && p.clock.is_none());
                    p.finish_scrub(at);
                    let reset = playing && (at == duration || !audio && at > 35. / 12.);
                    assert_eq!(
                        p.position(),
                        if reset { 0. } else { at },
                        "{file} {at} {playing} {looping}"
                    );
                }
            }
        }
    }
    println!("scrub_containers=3 positions=48 audio_device=off");
    Ok(())
}
