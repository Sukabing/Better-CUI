//! 单线程对照光栅器扫描线，覆盖不同源行长度、坐标步进、透明度和尾部。
//! 只使用内存中的合成像素。用脚本外的独立进程做前后版本交叉测速。
#![allow(dead_code)]
extern crate alloc;
#[path = "../vendor/hdrshot-egui-backend/src/color/mod.rs"]
mod color;
#[path = "../vendor/hdrshot-egui-backend/src/math/vec4.rs"]
pub mod vec4;
pub mod math {
    pub use crate::vec4;
}
#[path = "../vendor/hdrshot-egui-backend/src/egui_texture.rs"]
mod egui_texture;
#[path = "../vendor/hdrshot-egui-backend/src/raster/image_row.rs"]
mod image_row;
use color::{GenericImpl, SelectedImpl};
use egui::{Color32, TextureOptions, vec2};
use egui_texture::EguiTexture;
use std::{hint::black_box, time::Instant};

#[derive(Clone, Copy)]
pub enum ColorFieldOrder {
    Rgba,
    Bgra,
}

fn texture(width: usize, alpha: bool) -> EguiTexture {
    let mut rng = 6082003u32;
    let pixels: Vec<_> = (0..width * 9)
        .map(|_| {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            let [r, g, b, a] = rng.to_le_bytes();
            Color32::from_rgba_premultiplied(r, g, b, if alpha { a } else { 255 })
        })
        .collect();
    let mut tex = EguiTexture::new(
        ColorFieldOrder::Bgra,
        TextureOptions::LINEAR,
        [width, 9],
        &pixels,
    );
    // 模拟左上角纹理局部更新后，零坐标快捷值不同于 data[0]。
    tex.uv_zero_val = [67, 94, 242, 51];
    tex
}

fn verify() {
    let mut count = 0;
    for width in [1, 2, 3, 4, 7, 8, 9, 16, 23, 96, 257, 1024, 4096] {
        for alpha in [false, true] {
            let tex = texture(width, alpha);
            for len in (0..=40).chain([63, 64, 65, 257, 1001, 2160]) {
                for (x, scale) in [
                    (0., 1.),
                    (1., -1.),
                    (0., 0.),
                    (0.5, 0.),
                    (-0.4, 1.9),
                    (0.9, -2.),
                    (0.01, 0.000001),
                    (0.5 / width as f32, 1.0 / width as f32 * len as f32),
                ] {
                    for y in [-0.1, 0., 0.5 / 9., 0.224, 0.5, 0.997, 1., 1.1] {
                        let start = vec2(x, y);
                        let step = scale / len.max(1) as f32;
                        let first = 1 + len % 8;
                        let mut dst = vec![[25, 99, 129, 197]; len + 11];
                        let mut expected = dst.clone();
                        let mut uv = start;
                        for p in &mut expected[first..first + len] {
                            *p = GenericImpl.egui_blend_u8(tex.sample_bilinear(uv), *p);
                            uv.x += step;
                        }
                        image_row::draw(&tex, &mut dst[first..first + len], start, step);
                        assert!(
                            dst == expected,
                            "width={width} alpha={alpha} len={len} start={start:?} step={step}"
                        );
                        count += 1;
                    }
                }
            }
        }
    }
    println!("scanlines={count} guarded=true exact=true");
}

/// 每个目标像素独占两列源像素，让唯一的半透明采样点落到指定向量通道。
/// 它的权重为 0.75²，alpha 254 也足以改变混合结果。前后仍有不透明块及短尾。
fn verify_mixed_alpha() {
    const WIDTH: usize = 64;
    const LEN: usize = 27;
    let mut count = 0;
    for index in 0..LEN {
        for x in 0..2 {
            for y in 0..2 {
                for alpha in [0, 1, 127, 254, 255] {
                    let mut pixels = [Color32::BLACK; WIDTH * 2];
                    pixels[WIDTH * y + 2 * index + x] =
                        Color32::from_rgba_premultiplied(0, 0, 0, alpha);
                    let tex = EguiTexture::new(
                        ColorFieldOrder::Rgba,
                        TextureOptions::LINEAR,
                        [WIDTH, 2],
                        &pixels,
                    );
                    let start = vec2(
                        (0.75 + x as f32 * 0.5) / WIDTH as f32,
                        (0.75 + y as f32 * 0.5) / 2.,
                    );
                    let step = 2. / WIDTH as f32;
                    let mut dst = [[198, 142, 39, 231]; LEN + 2];
                    let mut expected = dst;
                    let mut uv = start;
                    for p in &mut expected[1..=LEN] {
                        *p = GenericImpl.egui_blend_u8(tex.sample_bilinear(uv), *p);
                        uv.x += step;
                    }
                    image_row::draw(&tex, &mut dst[1..=LEN], start, step);
                    assert_eq!(dst, expected, "index={index} corner={x},{y} alpha={alpha}");
                    count += 1;
                }
            }
        }
    }
    println!("mixed_alpha={count} guarded=true exact=true");
}

fn main() {
    verify();
    verify_mixed_alpha();
    for (w, n, alpha) in [
        (512, 1024, false),
        (1024, 541, false),
        (640, 1280, true),
        (1920, 1560, false),
        (3840, 2064, false),
        (832, 864, true),
    ] {
        let tex = texture(w, alpha);
        let mut dst = vec![[23, 43, 72, 255]; n];
        let mut times = vec![];
        for _ in 0..11 {
            let t = Instant::now();
            for i in 0..500 {
                image_row::draw(
                    black_box(&tex),
                    black_box(&mut dst),
                    vec2(0.001 * (i % 7) as f32, 0.0007 * i as f32),
                    0.993 / n as f32,
                );
            }
            times.push(t.elapsed().as_nanos() as f64 / (500 * n) as f64);
        }
        times.sort_by(f64::total_cmp);
        println!("width={w} n={n} alpha={alpha} ns_px={:.3}", times[5]);
    }
}
