//! 对照发布版逐像素检查预览纹理。离线计时使用同一套顶点、裁剪、纹理与 DPI，
//! 两条路径交替先后，计入光栅阶段的清屏和纹理更新，不包含 UI 生成与窗口提交。
use super::*;
use egui::{Color32, ColorImage, TextureOptions, pos2};

/// 相邻像素刻意跨越高对比度边界。平滑渐变无法充分暴露 UV 步进或舍入误差。
fn pattern([w, h]: [usize; 2], alpha: bool) -> ColorImage {
    let pixels = (0..w * h)
        .map(|i| {
            let x = i % w;
            let y = i / w;
            Color32::from_rgba_unmultiplied(
                (x * 37 + y * 53) as u8,
                (x * 11 + y * 7) as u8,
                (x ^ y) as u8,
                if alpha { (x + y * 97) as u8 } else { 255 },
            )
        })
        .collect();
    ColorImage::new([w, h], pixels)
}

#[test]
fn texture_span_edges_and_updates() {
    let mut c = Compare::new();
    let mut texture = c
        .ctx
        .load_texture("edges", pattern([97, 63], false), TextureOptions::LINEAR);
    for i in 0..28 {
        let dpi = [1., 1.25, 1.5, 2.][i % 4];
        match i {
            4 => texture.set_partial([0, 0], pattern([41, 23], true), TextureOptions::LINEAR),
            8 => texture.set(pattern([1, 1], true), TextureOptions::LINEAR),
            10 => texture.set(pattern([1, 29], false), TextureOptions::LINEAR),
            12 => texture.set(pattern([199, 1], false), TextureOptions::LINEAR),
            14 => texture.set(pattern([137, 101], true), TextureOptions::LINEAR),
            18 => texture.set(pattern([63, 127], false), TextureOptions::NEAREST),
            20 => texture.set(pattern([127, 63], true), TextureOptions::LINEAR_REPEAT),
            22 => texture.set(pattern([53, 39], false), TextureOptions::LINEAR),
            _ => {}
        }
        c.frame([373 + i, 221], dpi, i % 2, |ui| {
            let area = ui.max_rect();
            let p = ui.painter();
            p.rect_filled(area, 0, Color32::from_rgb(73, 103, 147));
            let shift = i as f32 * 0.1937;
            let uv = Rect::from_min_max(pos2(-0.123, 0.), pos2(1.035, 1.17));
            let mut mesh = egui::Mesh::with_texture(texture.id());
            mesh.add_rect_with_uv(
                area.expand(4.33).translate(vec2(shift, -shift)),
                uv,
                if i == 25 {
                    Color32::from_white_alpha(151)
                } else {
                    Color32::WHITE
                },
            );
            // 倒序 UV 和轻微旋转可使同一行跨越多个源行。
            if i == 26 {
                for v in &mut mesh.vertices {
                    v.uv.x = 1. - v.uv.x;
                }
            }
            if i == 27 {
                mesh.vertices[0].pos.y += 17.31;
            }
            p.with_clip_rect(area.shrink(1.37)).add(mesh);
        });
    }
}

#[test]
#[ignore = "固定画面性能对照，应在独立进程运行"]
fn texture_span_trace() {
    let mut c = Compare::new();
    for (kind, src, dst, alpha) in [
        ("up", [512, 512], [1024, 1024], false),
        ("down", [1024, 1024], [541, 541], false),
        ("alpha", [640, 360], [1280, 720], true),
        ("wide", [1920, 1080], [1560, 878], false),
        ("uhd", [3840, 2160], [2064, 1161], false),
        ("portrait", [832, 1216], [864, 1263], true),
    ] {
        let texture = c
            .ctx
            .load_texture("preview", pattern(src, alpha), TextureOptions::LINEAR);
        let mut times = vec![];
        for i in 0..28 {
            let t = i as f32 * 0.67;
            let pair = c.frame(dst, 1.5, i % 2, |ui| {
                let area = ui
                    .max_rect()
                    .expand(11.5 + t.sin() * 9.)
                    .translate(vec2(t.cos() * 1.87, t.sin() * 1.92));
                ui.painter().image(
                    texture.id(),
                    area,
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    Color32::WHITE,
                );
            });
            if i >= 4 {
                times.push(pair[1]);
            }
        }
        times.sort_by(f64::total_cmp);
        println!(
            "texture_span kind={kind} exact=28 measured=24 p50_ms={:.4} p95_ms={:.4}",
            times[11], times[22]
        );
    }
}

/// 连续缩放、负步长和横向 UV 为常量时，都必须保留逐次相加的坐标。
/// 在每条扫描线上覆盖短尾巴，两侧画不同底色，越过裁剪边界的写入也会被检测。
#[test]
fn texture_span_clip_flip_and_repeat_pixel() {
    let mut c = Compare::new();
    for size in [[1, 1], [2, 3], [31, 7], [257, 129]] {
        let texture = c
            .ctx
            .load_texture("scanline", pattern(size, true), TextureOptions::LINEAR);
        for i in 0..64 {
            let width = 15 + i * 7;
            let (u0, u1) = [
                (0., 1.),
                (1., 0.),
                (-2., 2.),
                (0., 0.),
                (0.5, 0.5),
                (0.75, 0.1),
                (-0.25, 0.001),
                (0.99, 2.3),
            ][i % 8];
            let (v0, v1) = [(0., 1.), (0., 0.), (1., 0.), (0.5, 0.5)][(i / 8) % 4];
            c.frame([width + 19, 81], 1., i % 2, |ui| {
                let area = ui.max_rect();
                let p = ui.painter();
                p.rect_filled(area, 0, Color32::from_rgb(73, 103, 147));
                let mut mesh = egui::Mesh::with_texture(texture.id());
                mesh.add_rect_with_uv(
                    area,
                    Rect::from_min_max(pos2(u0, v0), pos2(u1, v1)),
                    Color32::WHITE,
                );
                let cut = Rect::from_min_size(pos2((i % 9) as f32, 1.), vec2(width as f32, 79.));
                p.with_clip_rect(cut).add(mesh);
            });
        }
    }
}

/// 独立串行光栅器与窗口实际使用的光栅器接收同一帧的所有网格、裁剪和纹理更新。
/// 检查真实预览节点及其周围的文字、背景和小地图，避免只测孤立的矩形贴图。
#[test]
fn texture_span_canvas_preview() -> Result<()> {
    let mut c = Compare::new();
    let mut app = preview_example(&c.ctx)?;
    for i in 0..24 {
        app.animate(i as f32 * 0.31);
        c.frame([1440, 900], 1.5, i % 2, |ui| app.ui(ui));
    }
    Ok(())
}

/// 小窗口先仅显示很小的裁剪区域，再放大到覆盖窗口，随后切回原裁剪。
/// 串行渲染会清除保留状态，重新并行时不能误用较早一帧的网格。
#[test]
fn texture_span_parallel_threshold_and_return() {
    let mut c = Compare::new();
    c.incremental = true;
    let mut texture = c.ctx.load_texture(
        "threshold",
        pattern([257, 193], false),
        TextureOptions::LINEAR,
    );
    for i in 0..8 {
        if i == 3 || i == 6 {
            texture.set_partial([67, 79], pattern([93, 51], true), TextureOptions::LINEAR);
        }
        let large = matches!(i,1..=3|5..=7);
        c.frame([511, 479], 1.25, i % 2, |ui| {
            let area = ui.max_rect();
            let clip = if large {
                area
            } else {
                Rect::from_min_size(area.min, vec2(71., 55.))
            };
            ui.painter().with_clip_rect(clip).image(
                texture.id(),
                area,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        });
        if !large {
            assert!(c.drawn.is_none());
        } else if let Some(rows) = c.drawn {
            // 无线程池时允许串行回退。已分带的静止帧不应重画。
            if matches!(i, 2 | 7) {
                assert_eq!(rows, 0);
            }
            if matches!(i, 1 | 5) {
                assert_eq!(rows, 479);
            }
        }
    }
}

/// 图库和后端各持一份引用。对同一帧的重叠补丁应按顺序合成，
/// 且图库复用这份原图时不能读到任何补丁。发布版同时对照全部输出像素。
#[test]
fn texture_shared_frames_detach_and_free() {
    let mut c = Compare::new();
    let src = Arc::new(ColorImage::filled([2048, 2048], Color32::RED));
    let image = || egui::ImageData::Color(Arc::clone(&src));
    let options = TextureOptions::LINEAR;
    let mut texture = c.ctx.load_texture("shared", image(), options);
    let id = texture.id();
    let paint = |c: &mut Compare| {
        c.frame([173, 113], 1., 0, |ui| {
            ui.painter().image(
                id,
                ui.max_rect(),
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        });
    };
    paint(&mut c);
    assert_eq!(Arc::strong_count(&src), 2);
    texture.set_partial(
        [512, 512],
        ColorImage::filled([1024, 1024], Color32::GREEN),
        options,
    );
    texture.set_partial(
        [950, 950],
        ColorImage::filled([200, 200], Color32::BLUE),
        options,
    );
    paint(&mut c);
    assert_eq!(Arc::strong_count(&src), 1);
    assert!(src.pixels().iter().all(|&p| p == Color32::RED));
    assert!(c.rhs.contains(&Color32::BLUE.to_array()));
    assert!(c.rhs.contains(&Color32::GREEN.to_array()));
    texture.set(image(), options);
    paint(&mut c);
    assert_eq!(Arc::strong_count(&src), 2);
    drop(texture);
    c.frame([173, 113], 1., 1, |_| {});
    assert_eq!(Arc::strong_count(&src), 1);
}

/// 同一网格和编号下，瓦片缓存也必须跟随最新帧。刻意在直绘中间替换整图，
/// 再回到瓦片路径，最后清空一整块内部瓦片，检查旧图像是否有残留。
#[test]
fn texture_tiled_refresh_after_direct_and_partial() {
    use egui::epaint::{ImageDelta, Primitive};
    let id = egui::TextureId::Managed(12);
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(192., 192.));
    let mut mesh = egui::Mesh::with_texture(id);
    mesh.add_rect_with_uv(
        rect,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
    let jobs = [egui::ClippedPrimitive {
        clip_rect: rect,
        primitive: Primitive::Mesh(mesh),
    }];
    let options = TextureOptions::LINEAR;
    let full = |color| {
        Some(ImageDelta::full(
            ColorImage::filled([192, 192], color),
            options,
        ))
    };
    for order in [ColorFieldOrder::Rgba, ColorFieldOrder::Bgra] {
        let mut renderer = EguiSoftwareRender::new(order);
        let channels = |color: Color32| {
            let [r, g, b, a] = color.to_array();
            match order {
                ColorFieldOrder::Rgba => [r, g, b, a],
                ColorFieldOrder::Bgra => [b, g, r, a],
            }
        };
        let patch = ImageDelta::partial(
            [48, 48],
            ColorImage::filled([96, 96], Color32::TRANSPARENT),
            options,
        );
        for (tiled, change, center) in [
            (true, full(Color32::RED), Color32::RED),
            (true, full(Color32::GREEN), Color32::GREEN),
            (false, full(Color32::BLUE), Color32::BLUE),
            (true, None, Color32::BLUE),
            (true, Some(patch), Color32::TRANSPARENT),
        ] {
            let mut delta = egui::TexturesDelta::default();
            if let Some(change) = change {
                delta.push(id, change);
            }
            renderer = renderer.with_caching(tiled);
            let mut buf = vec![[0; 4]; 192 * 192];
            renderer.render(
                &mut BufferMutRef::new(&mut buf, 192, 192),
                &jobs,
                &delta,
                1.,
            );
            delta.clear();
            assert_eq!(buf[96 * 192 + 96], channels(center));
            if center == Color32::TRANSPARENT {
                assert_eq!(buf[8 * 192 + 8], channels(Color32::BLUE));
            }
        }
    }
}

/// 整图替换独立计时。预先分配两张交替提交，空绘制列表排除光栅和缩放耗时。
/// 每轮交换发布版和本地版的先后，并确认旧的图库帧已释放，新的仍为共享引用。
#[test]
#[ignore = "连续预览纹理替换性能对照，应在独立进程运行"]
fn texture_shared_upload_trace() {
    for size in [[512, 384], [2048, 2048]] {
        let frames = [Color32::RED, Color32::GREEN].map(|c| Arc::new(ColorImage::filled(size, c)));
        let mut reference =
            old::EguiSoftwareRender::new(old::ColorFieldOrder::Rgba).with_caching(false);
        let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Rgba).with_caching(false);
        let mut times = [Vec::new(), Vec::new()];
        let mut dst = [[0; 4]];
        for i in 0..28 {
            let mut delta = egui::TexturesDelta::default();
            let image = egui::ImageData::Color(Arc::clone(&frames[i % 2]));
            delta.push(
                egui::TextureId::Managed(12),
                egui::epaint::ImageDelta::full(image, TextureOptions::LINEAR),
            );
            let first = (i / 2) % 2;
            for k in [first, 1 - first] {
                let start = Instant::now();
                if k == 0 {
                    reference.render(&mut old::BufferMutRef::new(&mut dst, 1, 1), &[], &delta, 1.);
                } else {
                    renderer.render(&mut BufferMutRef::new(&mut dst, 1, 1), &[], &delta, 1.);
                }
                let ns = start.elapsed().as_nanos();
                if i >= 4 {
                    times[k].push(ns);
                }
            }
            delta.clear();
            assert_eq!(Arc::strong_count(&frames[i % 2]), 2);
            assert_eq!(Arc::strong_count(&frames[1 - i % 2]), 1);
        }
        for t in &mut times {
            t.sort_unstable();
        }
        println!(
            "texture_upload size={size:?} bytes={} measured=24 old_p50_ns={} old_p95_ns={} new_p50_ns={} new_p95_ns={}",
            size[0] * size[1] * 4,
            times[0][11],
            times[0][22],
            times[1][11],
            times[1][22]
        );
    }
}
