//! 复用查看器的单脉冲样例和变帧率原片，无需后端、模型或声卡。
use super::{
    Input, Modifiers, PointerButton, Pos2, RawInput, Rect, calibration, gesture, setup,
    text_control, tick, vec2,
};
use crate::{
    gallery::{Original, ViewerAction},
    media::{
        self,
        mux::{Companion, Container, Job},
    },
};
use anyhow::{Result, ensure};
use std::{
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

fn video() -> Result<Arc<Original>> {
    Ok(Arc::new(media::local(Path::new("examples/timing.mp4"))?.1))
}

#[test]
fn mux_viewer_menu_uses_current_media_without_submitting() -> Result<()> {
    for ((pixels, source), prompt) in [
        (
            media::local(Path::new("examples/timing.mp4"))?,
            "选择本地音频",
        ),
        (media::read("test.wav", &calibration()[..])?, "选择本地原片"),
    ] {
        let (ctx, mut app) = setup();
        let before = app.doc.clone();
        app.gallery
            .insert(&ctx, "2".into(), pixels, Some(source), false);
        app.gallery.open("2", 0);
        tick(&ctx, &mut app, vec![]);
        let player = app.gallery.player.as_mut().unwrap();
        player.toggle();
        let position = player.position();
        let at = text_control(&ctx, &mut app, "音视频混流", 0.);
        gesture(&ctx, &mut app, at, at);
        tick(&ctx, &mut app, vec![]);
        if media::internal_only() {
            assert!(!egui::Popup::is_any_open(&ctx));
        } else {
            for label in [prompt, "导出 MKV"] {
                text_control(&ctx, &mut app, label, 0.);
            }
            let pos = text_control(&ctx, &mut app, "导出 MP4", 0.);
            // 菜单必须在视频之上。直接截获查看器事件，不打开系统文件对话框。
            assert!(app.take_blit().is_none());
            let mut action = None;
            for pressed in [true, false] {
                let raw = RawInput {
                    events: vec![
                        Input::PointerMoved(pos),
                        Input::PointerButton {
                            pos,
                            pressed,
                            button: PointerButton::Primary,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
                    ..Default::default()
                };
                ctx.run_ui(raw, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        if let Some(a) = app.gallery.show(ui, None, None) {
                            assert!(action.replace(a).is_none());
                        }
                    });
                })
                .textures_delta
                .clear();
            }
            let Some(ViewerAction::Mux(source, Container::Mp4)) = action else {
                anyhow::bail!("混流菜单未返回预期操作");
            };
            let player = app.gallery.player.as_ref().unwrap();
            assert!(player.matches(&source) && !player.playing);
            assert_eq!(player.position(), position);
        }
        assert!(app.gallery.opened && app.runs.is_empty() && app.doc == before);
    }
    Ok(())
}

#[test]
fn mux_source_types_and_output_checks() -> Result<()> {
    let video = video()?;
    let audio = media::read("test.wav", &calibration()[..])?.1;
    assert!(matches!(
        Companion::for_source(&video),
        Some(Companion::Audio)
    ));
    assert!(matches!(
        Companion::for_source(&audio),
        Some(Companion::Video)
    ));
    let dir = tempfile::tempdir()?;
    let wrong = dir.path().join("bad.m3u8");
    fs::write(&wrong, b"#EXTM3U")?;
    let dest = dir.path().join("out.mp4");
    assert!(Job::start(video.clone(), &wrong, dest.clone(), Container::Mp4).is_err());
    assert!(Job::start(video.clone(), &audio.path, dest.clone(), Container::Mkv).is_err());
    fs::write(&dest, b"original")?;
    assert!(Job::start(video, &audio.path, dest.clone(), Container::Mp4).is_err());
    assert_eq!(fs::read(dest)?, b"original");
    Ok(())
}

fn finish(mut job: Job) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !job.poll()? {
        ensure!(Instant::now() < deadline, "等待测试混流超时");
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

#[test]
#[ignore = "需要 FFmpeg 和 FFprobe"]
fn mux_ffmpeg_replaces_audio_preserves_vfr_and_pads_or_trims() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("-新音轨 & 1.WAV");
    let dest = dir.path().join("混流成品.mp4");
    fs::write(&path, calibration())?;
    let video = video()?;
    let starts = video.frame_starts.clone();
    let cached = video.path.to_path_buf();
    let job = Job::start(video, &path, dest.clone(), Container::Mp4)?;
    assert!(cached.is_file() && !dest.try_exists()?);
    finish(job)?;
    assert!(!cached.try_exists()?);
    let result = media::local(&dest)?.1;
    assert_eq!(result.frame_starts, starts);
    assert!(result.media.is_some_and(|info| info.video && info.audio));
    let pcm: Vec<_> = media::test_pcm(&result.path, 0., 48000, 2)?
        .into_iter()
        .flatten()
        .collect();
    let (frames, rest) = pcm.as_chunks::<8>();
    assert!(rest.is_empty());
    let samples: Vec<_> = frames
        .iter()
        .map(|v| f32::from_le_bytes(v[..4].try_into().unwrap()).abs())
        .collect();
    // 原片含四个脉冲。替换后只留下新音轨中点的一个脉冲，一秒以后应补静音。
    assert!(
        samples.len().abs_diff(119520) < 2400,
        "frames={}",
        samples.len()
    );
    assert!(samples[23000..25000].iter().any(|&s| s > 0.1));
    assert!(
        samples
            .iter()
            .enumerate()
            .all(|(i, &s)| i.abs_diff(24000) < 2400 || s < 0.01)
    );

    // 反向入口，使用更长的纯音频缓存和更短的本地视频，另存 MKV。
    let mut long = calibration();
    long.resize(64044, 0);
    long[4..8].copy_from_slice(&64036u32.to_le_bytes());
    long[40..44].copy_from_slice(&64000u32.to_le_bytes());
    let audio = Arc::new(media::read("long.wav", &long[..])?.1);
    let short = Path::new("examples/timing-b.mp4");
    let result = dir.path().join("短片.mkv");
    finish(Job::start(audio, short, result.clone(), Container::Mkv)?)?;
    let info = media::local(&result)?.1.media.unwrap();
    assert!(info.audio && info.video && (info.seconds - 1.6).abs() < 0.06);
    Ok(())
}

#[test]
#[ignore = "需要 FFmpeg"]
fn mux_ffmpeg_does_not_publish_cancelled_failed_or_racing_outputs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let audio = dir.path().join("音轨.wav");
    let dest = dir.path().join("out.mp4");
    let start = || Job::start(video()?, &audio, dest.clone(), Container::Mp4);
    fs::write(&audio, b"not audio")?;
    assert!(finish(start()?).is_err());
    assert!(!dest.try_exists()?);
    fs::write(&audio, calibration())?;
    drop(start()?);
    assert!(!dest.try_exists()?);
    let job = start()?;
    fs::write(&dest, b"do not overwrite")?;
    assert!(finish(job).is_err());
    assert_eq!(fs::read(dest)?, b"do not overwrite");
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    Ok(())
}
