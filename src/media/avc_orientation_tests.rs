//! 参考轨使用未旋转的解码结果，逐像素独立计算逆坐标。
//! 小片直接修改内存中的视频轨矩阵，不依赖 FFmpeg 或外部编解码器。
use super::*;
use std::time::Instant;

const ONE: i32 = 1 << 16;
const LEFT: [i32; 4] = [0, -ONE, ONE, 0];

/// timing.mp4 的第一条轨是视频。仅替换 tkhd 的 36 字节矩阵，并确认原本为单位阵。
fn fixture([a, b, c, d]: [i32; 4]) -> Vec<u8> {
    let mut data = include_bytes!("../../examples/timing.mp4").to_vec();
    let start = data.windows(4).position(|w| w == b"tkhd").unwrap() + 4;
    let matrix = start
        + match data[start] {
            0 => 40,
            1 => 52,
            _ => panic!("tkhd version"),
        };
    let encode = |values: [i32; 9]| {
        values
            .into_iter()
            .flat_map(i32::to_be_bytes)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        &data[matrix..matrix + 36],
        encode([ONE, 0, 0, 0, ONE, 0, 0, 0, 1 << 30])
    );
    data[matrix..matrix + 36].copy_from_slice(&encode([a, b, 0, c, d, 0, 0, 320 * ONE, 1 << 30]));
    data
}

#[test]
fn orientation_orthogonal_and_unsupported() -> Result<()> {
    // 奇数边长也会出现在缩放后的缩略图，特别检查镜像时保持中间一行。
    let input = ColorImage::new([2, 3], (0..6).map(C::from_gray).collect());
    for (axes, expected) in [
        ([1, 0, 0, 1], [0, 1, 2, 3, 4, 5]),
        ([-1, 0, 0, 1], [1, 0, 3, 2, 5, 4]),
        ([1, 0, 0, -1], [4, 5, 2, 3, 0, 1]),
        ([-1, 0, 0, -1], [5, 4, 3, 2, 1, 0]),
        ([0, -1, 1, 0], [1, 3, 5, 0, 2, 4]),
        ([0, 1, -1, 0], [4, 2, 0, 5, 3, 1]),
        ([0, 1, 1, 0], [0, 2, 4, 1, 3, 5]),
        ([0, -1, -1, 0], [5, 3, 1, 4, 2, 0]),
    ] {
        let view = Orientation::read(axes.map(|v| v * ONE))?;
        let out = view.arrange(input.clone());
        assert_eq!(out.resolution(), if axes[0] == 0 { [3, 2] } else { [2, 3] });
        assert!(out.pixels().iter().map(|v| v.r()).eq(expected));
    }
    for matrix in [
        [0; 4],
        [ONE, 1, 0, ONE],
        [ONE, 0, 0, ONE * 2],
        [0, i32::MIN, ONE, 0],
    ] {
        assert!(Orientation::read(matrix).is_err());
    }
    Ok(())
}

/// 验证同一条变帧率轨道在封面、分镜扫描和从任意同步点恢复时显示相同的逻辑帧。
#[test]
fn orientation_vfr_paths() -> Result<()> {
    let bytes = fixture(LEFT);
    let (poster, src) = read_avc("turn.mp4", &bytes[..])?;
    let mut original = Movie::open(File::open("examples/timing.mp4")?)?;
    let info = src.media.unwrap();
    assert!(info.audio && info.variable && info.codec == Codec::OpenH264);
    assert_eq!(info.size, [176, 320]);
    assert_eq!(src.frame_starts, original.times.starts);
    let cancel = AtomicBool::new(false);
    let mut refs = Vec::new();
    original.run(0., &cancel, |_, f| {
        let pixels = convert(f, [320, 176]);
        let mut rotated = ColorImage::filled([176, 320], C::BLACK);
        for y in 0..176 {
            for x in 0..320 {
                rotated[(y, 319 - x)] = pixels[(x, y)];
            }
        }
        refs.push(rotated);
        true
    })?;
    assert_eq!(refs.len(), 21);
    super::checks::same(&poster, &refs[0], 0);
    let mut n = 0;
    scan_avc(&src.path, &cancel, |frame| {
        super::checks::same(frame, &refs[n], n);
        n += 1;
    })?;
    assert_eq!(n, 21);
    let dir = tempfile::tempdir()?;
    let export = dir.path().join("saved.mp4");
    src.save(&export)?;
    assert_eq!(std::fs::read(export)?, bytes);
    let mut player = Player::new(Arc::new(src), 640);
    player.playing = false;
    let ctx = egui::Context::default();
    for i in [20, 0, 11, 12, 1, 17, 8] {
        player.seek(player.source.frame_starts[i]);
        let deadline = Instant::now() + Duration::from_secs(4);
        while player.waiting {
            player.update(&ctx);
            ensure!(
                player.error.is_empty() && Instant::now() < deadline,
                "跳转失败 {}",
                player.error
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        super::checks::same(player.frame.as_ref().unwrap(), &refs[i], i);
    }
    println!(
        "orientation_vfr frames={n} scan=match timestamps=match seeks=7 poster=match export=identical audio=present"
    );
    Ok(())
}

/// 大片通过两条独立途径重建，单路横屏按显示序号作为参考，双路竖屏按同步段回传。
/// 只保留当前参考帧和有界通道，不为比较而缓存全部 900 帧。
#[test]
fn orientation_uhd_portrait() -> Result<()> {
    if std::env::var("BETTER_CUI_PORTRAIT_TEST").as_deref() != Ok("1") {
        return Ok(());
    }
    let normal = Path::new("target/rotatevid-landscape.mp4");
    let turn = Path::new("target/rotatevid-portrait.mp4");
    let mut movie = Movie::open(File::open(normal)?)?;
    let (info, cover, times) = poster(turn)?;
    ensure!(
        movie.info.size == [3840, 2160]
            && info.size == [2160, 3840]
            && movie.count == 900
            && times == movie.times.starts,
        "校准片尺寸或时序不符"
    );
    assert_eq!(cover.resolution(), [360, 640]);
    let stop = AtomicBool::new(false);
    let mut count = 0;
    std::thread::scope(|s| -> Result<()> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let cancel = &stop;
        let task = s.spawn(move || {
            stream(
                File::open(turn)?,
                Some(File::open(turn)?),
                false,
                0.,
                [1080, 1920],
                cancel,
                |f| tx.send(f).is_ok(),
            )
        });
        movie.run(0., &stop, |end, yuv| {
            let (t, image) = rx
                .recv_timeout(Duration::from_secs(15))
                .expect("竖屏解码漏帧");
            assert_eq!(end, t);
            assert_eq!(image.resolution(), [1080, 1920]);
            let landscape = convert(yuv, [1920, 1080]);
            for (y, row) in image.pixels().as_chunks::<1080>().0.iter().enumerate() {
                for (x, pixel) in row.iter().enumerate() {
                    if *pixel != landscape.pixels()[x * 1920 + 1919 - y] {
                        panic!("frame={count}, x={x}, y={y}");
                    }
                }
            }
            count += 1;
            true
        })?;
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(5)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
        task.join().unwrap()?;
        Ok(())
    })?;
    assert_eq!(count, 900);
    println!(
        "orientation_uhd frames={count} timestamps=match display=2160x3840 preview=1080x1920 pixels={} changed=0",
        count * 1920 * 1080
    );
    Ok(())
}
