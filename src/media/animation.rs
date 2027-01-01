//! GIF 与动态 WebP 的软件播放。image 负责把增量帧、透明处置与上一次画面合成。
//! 每个接收包附带这一帧结束的绝对时间，暂停、定位和循环不依赖平均帧率。
use super::{Codec, Info, avc};
use anyhow::{Context, Result, ensure};
use egui::ColorImage;
use image::{
    AnimationDecoder, ImageDecoder, RgbaImage,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
};
use std::{
    fs::File,
    io::BufReader,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub fn webp_is_animated(path: &Path) -> Result<bool> {
    Ok(WebPDecoder::new(BufReader::new(File::open(path)?))?.has_animation())
}

fn frames(file: File, webp: bool) -> Result<([usize; 2], image::Frames<'static>)> {
    fn limited<D: ImageDecoder + AnimationDecoder<'static>>(
        mut d: D,
    ) -> Result<([usize; 2], image::Frames<'static>)> {
        let (w, h) = d.dimensions();
        ensure!(
            w > 0 && h > 0 && w <= 8192 && h <= 8192 && u64::from(w) * u64::from(h) <= 16_777_216,
            "动图尺寸超出限制"
        );
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(192 << 20);
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        d.set_limits(limits)?;
        Ok(([w as usize, h as usize], d.into_frames()))
    }
    let reader = BufReader::new(file);
    if webp {
        limited(WebPDecoder::new(reader)?)
    } else {
        limited(GifDecoder::new(reader)?)
    }
}

fn resize(rgba: RgbaImage, size: [usize; 2]) -> Vec<u8> {
    if rgba.dimensions() == (size[0] as u32, size[1] as u32) {
        rgba.into_raw()
    } else {
        image::imageops::resize(
            &rgba,
            size[0] as u32,
            size[1] as u32,
            image::imageops::FilterType::Triangle,
        )
        .into_raw()
    }
}

/// 不收集所有 RGBA 帧。探测时总解码像素也有上限，避免微小压缩包长期占用工作线程。
/// 浏览器通常会把零延迟当作短暂停留，在这里采用 100 ms，其他帧保留文件中的时长。
fn delay(frame: &image::Frame) -> f64 {
    let (num, den) = frame.delay().numer_denom_ms();
    if num == 0 {
        0.1
    } else {
        f64::from(num) / f64::from(den) / 1000.
    }
}

pub fn poster(path: &Path, webp: bool) -> Result<(Info, ColorImage, Vec<f64>)> {
    let (size, frames) = frames(File::open(path)?, webp)?;
    let mut info = Info {
        size,
        tracks: Default::default(),
        video: true,
        seconds: 0.,
        fps: 0.,
        variable: false,
        codec: Codec::Animation,
    };
    let mut poster = None;
    let mut starts = Vec::new();
    for frame in frames {
        let frame = frame?;
        starts.push(info.seconds);
        let count = starts.len();
        ensure!(
            count <= 8192 && (count as u64) * size[0] as u64 * size[1] as u64 <= 512_000_000,
            "动图超过帧数或累计像素限制"
        );
        info.seconds += delay(&frame);
        ensure!(info.seconds <= 86400., "动图时长超过限制");
        if poster.is_none() {
            let dest = avc::scaled(info, 640);
            poster = Some(ColorImage::from_rgba_unmultiplied(
                dest,
                &resize(frame.into_buffer(), dest),
            ));
        }
    }
    let poster = poster.context("动图没有可用帧")?;
    info.fps = starts.len() as f64 / info.seconds;
    Ok((info, poster, starts))
}

/// 调用者已经通过 poster 校验同一临时文件。定位必须从起点重建前面的处置状态，
/// 只缩放和发送目标时刻之后的帧。切换文件时接收端关闭，阻塞的发送也会被唤醒。
pub fn stream(
    file: File,
    webp: bool,
    start: f64,
    size: [usize; 2],
    cancel: &AtomicBool,
    mut send: impl FnMut((f64, Vec<u8>)) -> bool,
) -> Result<()> {
    let (_, frames) = frames(file, webp)?;
    let mut end = 0.;
    for frame in frames {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let frame = frame?;
        end += delay(&frame);
        if end > start + 1e-9 && !send((end, resize(frame.into_buffer(), size))) {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Frame, codecs::gif::GifEncoder};

    /// 最后一帧显著短于平均值。按平均帧率换算索引会错误返回第二帧。
    #[test]
    fn vhs_variable_delays_transparency_and_static_webp() -> Result<()> {
        let file = tempfile::Builder::new().suffix(".gif").tempfile()?;
        {
            let mut gif = GifEncoder::new(file.reopen()?);
            for (delay, color) in [
                (80, [255, 0, 0, 255]),
                (380, [0, 255, 0, 255]),
                (40, [0, 0, 255, 255]),
            ] {
                let mut img = RgbaImage::from_pixel(5, 4, image::Rgba(color));
                img.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
                gif.encode_frame(Frame::from_parts(
                    img,
                    0,
                    0,
                    Delay::from_numer_denom_ms(delay, 1),
                ))?;
            }
        }
        let (info, first, starts) = poster(file.path(), false)?;
        assert_eq!(starts.len(), 3);
        assert_eq!(first[(0, 0)].a(), 0);
        assert!((info.seconds - 0.5).abs() < 1e-6);
        for (at, channel) in [
            (0.0, 0),
            (0.079, 0),
            (0.08, 1),
            (0.459, 1),
            (0.46, 2),
            (0.499, 2),
        ] {
            let mut frames = vec![];
            stream(
                File::open(file.path())?,
                false,
                at,
                [5, 4],
                &AtomicBool::new(false),
                |(end, bytes)| {
                    frames.push((end, bytes));
                    false
                },
            )?;
            assert_eq!(frames.len(), 1);
            assert_eq!(frames[0].1[4 + channel], 255);
        }
        let (_, source) = crate::media::read("test.gif", std::fs::File::open(file.path())?)?;
        let mut player = crate::media::Player::new(std::sync::Arc::new(source), 640);
        // Pointer 仍按在进度条右端，未触发松手时的 seek 钳位。
        let ctx = egui::Context::default();
        player.scrub_to(player.info.seconds, &ctx);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while player.frame.is_none() {
            player.update(&ctx);
            assert!(std::time::Instant::now() < deadline, "未显示拖动末帧");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let shown = player.frame.as_ref().unwrap();
        assert_eq!(shown[(0, 0)].a(), 0);
        assert_eq!(shown[(1, 0)].b(), 255);
        assert!(player.clock.is_none() && player.playing);
        player.seek(0.32);
        player.step_frame(true);
        assert!((player.position() - 0.46).abs() < 1e-8);
        player.step_frame(false);
        assert!((player.position() - 0.08).abs() < 1e-8);
        player.step_frame(false);
        assert_eq!(player.position(), 0.);
        // 动图的处置状态也属于解码缓存。暂停定位后只保留显示像素，
        // 恢复时重新合成到相同位置，透明区仍要一致。
        let ctx = egui::Context::default();
        for playing in [false, true] {
            if playing {
                player.toggle();
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            loop {
                player.update(&ctx);
                assert!(player.error.is_empty(), "{}", player.error);
                if !player.waiting {
                    break;
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(player.decoder.is_some(), playing);
            assert_eq!(player.frame.as_ref().unwrap().pixels(), first.pixels());
        }
        let mut webp = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(3, 2, image::Rgba([90, 120, 150, 180]))
            .write_to(&mut webp, image::ImageFormat::WebP)?;
        let (img, source) = crate::media::read("static.webp", &webp.into_inner()[..])?;
        assert!(source.media.is_none());
        assert_eq!(img.resolution(), [3, 2]);
        assert_eq!(img[(0, 0)].a(), 180);
        Ok(())
    }
}
