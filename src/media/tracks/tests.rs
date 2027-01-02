//! 用真实 AAC-LC 编码、原文件预览和控件点击验证双轨。接收 PCM 而不打开声卡，
//! 验收不改变系统音量，也不依赖声卡是否空闲。
use super::*;
use crate::media::{self, Codec, audio, mux};
use anyhow::{Context as _, Result};
use egui::{Context, Event, Pos2, RawInput, Rect, vec2};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

#[test]
fn tracks_use_container_order_and_ignore_invalid_lengths() {
    let tracks = Tracks::collect([(false, 1.), (true, 2.), (true, f64::INFINITY)].into_iter());
    assert_eq!((tracks.count, tracks.default, tracks.end), (3, 1, 2.));
    let streams = serde_json::json!([
        {"codec_type":"video","index":0},{"codec_type":"audio","index":4},
        {"codec_type":"subtitle","index":6},
        {"codec_type":"audio","index":8,"disposition":{"default":1}}
    ]);
    let tracks = Tracks::external(streams.as_array().unwrap(), true);
    assert_eq!((tracks.count, tracks.default), (2, 1));
}

/// 模拟从速率菜单点击选轨，验证实际控件能命中，切换时不重建画面。
fn click(ctx: &Context, player: &mut Player, label: &str) {
    let mut frame = |events| {
        let mut out = ctx.run_ui(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 500.))),
                ..Default::default()
            },
            |ui| {
                ui.allocate_ui(vec2(1150., 42.), |ui| player.controls(ui));
            },
        );
        out.textures_delta.clear();
        out.shapes.into_iter().find_map(|s| {
            if let egui::Shape::Text(t) = s.shape
                && t.galley.text() == label
            {
                Some(t.pos + t.galley.size() * 0.5)
            } else {
                None
            }
        })
    };
    for _ in 0..3 {
        frame(vec![]);
    }
    let pos = frame(vec![]).unwrap_or_else(|| panic!("未找到播放器控件 {label}"));
    for pressed in [true, false] {
        frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                pressed,
                button: egui::PointerButton::Primary,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
    }
}

fn player(path: &Path, at: f64) -> Result<Player> {
    let (_, src) = media::local(path)?;
    let mut player = Player::new(Arc::new(src), 640);
    player.playing = false;
    player.seek(at);
    let ctx = Context::default();
    let start = Instant::now();
    while player.waiting {
        player.update(&ctx);
        anyhow::ensure!(player.error.is_empty(), "{}", player.error);
        anyhow::ensure!(start.elapsed() < Duration::from_secs(8), "定位超时");
        std::thread::sleep(Duration::from_millis(3));
    }
    Ok(player)
}

/// 检查第一段有声信号的起点和实际频率，防止仅改 UI 标签而解码器仍返回首轨。
fn check(player: &Player, hz: f32, delay: f64, external: bool) -> Result<()> {
    #[cfg(all(windows, feature = "metrics"))]
    let mut meter = crate::metrics::Meter::new()?;
    #[cfg(all(windows, feature = "metrics"))]
    if external {
        meter.prepare_decoder()?;
    }
    let (pipe, rx) = audio::decode_track(player, 48000, 1)?;
    assert_eq!(pipe.is_some(), external);
    let mut samples = Vec::new();
    // 让 FFmpeg 保持管道背压，不能在取第一份进程显存样本前就将声音全部读完。
    #[cfg(all(windows, feature = "metrics"))]
    let mut pipe = pipe;
    #[cfg(not(all(windows, feature = "metrics")))]
    let _pipe = pipe;
    loop {
        #[cfg(all(windows, feature = "metrics"))]
        {
            meter.sample()?;
            if let Some(child) = &mut pipe {
                child.sample_audio(&mut meter, samples.is_empty())?;
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        anyhow::ensure!(samples.len() <= 48000 * 4, "只可使用短测试片");
        match rx.recv_timeout(Duration::from_secs(4)) {
            Ok(buf) => samples.extend(
                buf.chunks_exact(4)
                    .map(|b| f32::from_le_bytes(b.try_into().unwrap())),
            ),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(e) => return Err(e.into()),
        }
    }
    #[cfg(all(windows, feature = "metrics"))]
    if external {
        meter.report_startup("track")?;
    } else {
        meter.report()?;
    }
    let start = samples
        .iter()
        .position(|s| s.abs() > 0.035)
        .context("未收到测试音频")?;
    let expected = ((delay - player.at).max(0.) * 48000.).round() as usize;
    assert!(
        start.abs_diff(expected) <= 96,
        "start={start} want={expected} at={}",
        player.at
    );
    let wave = samples
        .get(start + 960..start + 10560)
        .context("音轨过短")?;
    let actual = wave.windows(2).filter(|s| s[0] <= 0. && s[1] > 0.).count() as f32 * 5.;
    assert!((actual - hz).abs() <= 5., "got {actual} expected {hz}");
    Ok(())
}

#[test]
#[ignore = "由 scripts/compat/audio_tracks.py 准备隔离的双轨、迟起与长尾音频"]
fn tracks_playback_and_timeline() -> Result<()> {
    let root = std::path::PathBuf::from(
        std::env::var_os("BETTER_CUI_TRACK_FIXTURES").context("需要临时测试目录")?,
    );
    let temp = tempfile::tempdir()?;
    let out = temp.path().join("mix.mp4");
    mux::write(
        &root.join("original.mp4"),
        &root.join("new.wav"),
        &out,
        mux::Options {
            keep_original: true,
            fit_audio: false,
        },
        false,
    )?;
    media::timing_tests::replay_history_video(&out, 1)?;
    println!("history_mux_navigation track=2 volume=37 position=0.75 paused=true");
    let mut p = player(&out, 0.375)?;
    assert!(p.info.codec == Codec::OpenH264);
    assert_eq!((p.info.tracks.count, p.track), (2, 0));
    check(&p, 880., 0., false)?;
    let image = p.frame.clone().unwrap();
    let ctx = Context::default();
    click(&ctx, &mut p, "1× · 音轨 1");
    click(&ctx, &mut p, "音轨 2");
    assert_eq!((p.track, p.at, p.origin), (1, 0.375, 0.375));
    assert!(
        p.muted
            && !p.playing
            && p.audio.is_none()
            && Arc::ptr_eq(&image, p.frame.as_ref().unwrap())
    );
    check(&p, 440., 0., false)?;
    click(&ctx, &mut p, "1× · 音轨 2");
    click(&ctx, &mut p, "音轨 1 · 默认");
    assert_eq!(p.track, 0);
    p.select_track(1);
    p.seek(0.625);
    check(&p, 440., 0., false)?;
    p.select_track(999);
    assert_eq!(p.track, 1);
    let p = player(&root.join("second-default.mp4"), 0.2)?;
    assert_eq!(p.track, 1);
    check(&p, 880., 0., false)?;
    // 音轨尾部不能因画面已完结而无法定位，也不能改变供导演使用的画面时长。
    let p = player(&root.join("tail.mp4"), 1.5)?;
    assert_eq!(
        (p.source.media.unwrap().seconds, p.info.seconds, p.at),
        (1., 2., 1.5)
    );
    assert_eq!(p.frame_index(), Some(23));
    check(&p, 440., 0., false)?;
    let end = player(&root.join("tail.mp4"), 2.)?;
    assert_eq!((end.position(), end.frame_index()), (2., Some(23)));
    let ext = root.join("tail-external.mp4");
    let tail = player(&ext, 1.5)?;
    assert!(tail.info.codec == Codec::Ffmpeg && tail.source.frame_starts.is_empty());
    assert_eq!(
        (
            tail.source.media.unwrap().seconds,
            tail.info.seconds,
            tail.at
        ),
        (1., 2., 1.5)
    );
    check(&tail, 440., 0., true)?;
    let end = player(&ext, 2.)?;
    assert_eq!(end.position(), 2.);
    assert!(tail.frame.unwrap().pixels() == end.frame.unwrap().pixels());
    let mut dual = player(&root.join("dual-aac.mkv"), 0.25)?;
    assert_eq!(dual.track, 1);
    check(&dual, 880., 0., true)?;
    dual.select_track(0);
    check(&dual, 440., 0., true)?;
    for t in [0., 0.2, 0.7] {
        let mut p = player(&root.join("late.mkv"), t)?;
        assert!(p.info.codec == Codec::Ffmpeg);
        assert_eq!(p.track, 1);
        check(&p, 880., 0.5, true)?;
        p.select_track(0);
        check(&p, 440., 0., true)?;
    }
    println!(
        "track_menu=ok default=first+second native=440/880 external=440/880 delay_ms=500 tail_ms=1000"
    );
    Ok(())
}
