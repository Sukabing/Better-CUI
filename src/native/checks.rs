//! 公共输入逐字节对照。旧版来自 Cargo registry，避免误把本地光栅器当成自己的基准。
use super::*;
use raster_reference as old;

#[path = "panel_checks.rs"]
mod panel;
#[path = "texture_checks.rs"]
mod texture;

struct Compare {
    ctx: Context,
    reference: old::EguiSoftwareRender,
    bands: EguiSoftwareRender,
    lhs: Vec<[u8; 4]>,
    rhs: Vec<[u8; 4]>,
    tiled: bool,
    incremental: bool,
    previous: Option<Previous>,
    drawn: Option<usize>,
    cached_frames: usize,
    time: f64,
    #[cfg(feature = "metrics")]
    only: Option<Kind>,
}

impl Compare {
    fn new() -> Self {
        Self {
            ctx: Cpu::new().ctx,
            reference: old::EguiSoftwareRender::new(old::ColorFieldOrder::Rgba).with_caching(false),
            bands: EguiSoftwareRender::new(ColorFieldOrder::Rgba).with_caching(false),
            lhs: vec![],
            rhs: vec![],
            tiled: false,
            incremental: false,
            previous: None,
            drawn: None,
            cached_frames: 0,
            time: 0.,
            #[cfg(feature = "metrics")]
            only: None,
        }
    }

    /// 同一次 UI、同一份纹理增量。计时只包含清空目标和绘制，顺序交替以减小缓存偏差。
    fn frame(
        &mut self,
        size: [usize; 2],
        dpi: f32,
        first: usize,
        ui: impl FnMut(&mut egui::Ui),
    ) -> [f64; 2] {
        let [w, h] = size;
        self.time += 0.125;
        let mut input = RawInput {
            time: Some(self.time),
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(w as f32, h as f32) / dpi,
            )),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(dpi);
        let mut out = self.ctx.run_ui(input, ui);
        assert_eq!(out.pixels_per_point, dpi);
        let shapes = out.shapes;
        #[cfg(feature = "metrics")]
        let shapes = if let Some(filter) = self.only {
            shapes
                .into_iter()
                .filter(|s| Kind::of(&s.shape) == filter)
                .collect()
        } else {
            shapes
        };
        let jobs = self.ctx.tessellate(shapes, dpi);
        let tiled = requires_tiles(&jobs, dpi);
        self.cached_frames += usize::from(tiled);
        if self.tiled != tiled {
            let old = std::mem::replace(
                &mut self.reference,
                old::EguiSoftwareRender::new(old::ColorFieldOrder::Rgba),
            );
            self.reference = old.with_caching(tiled);
            let new = std::mem::replace(
                &mut self.bands,
                EguiSoftwareRender::new(ColorFieldOrder::Rgba),
            );
            self.bands = new.with_caching(tiled);
            self.tiled = tiled;
        }
        let mut copy = jobs.clone();
        self.lhs.resize(w * h, [0; 4]);
        self.rhs.resize(w * h, [0; 4]);
        let mut times = [0.; 2];
        for i in [first, 1 - first] {
            let now = Instant::now();
            if i == 0 {
                self.lhs.fill([0; 4]);
                self.reference.render(
                    &mut old::BufferMutRef::new(&mut self.lhs, w, h),
                    &jobs,
                    &out.textures_delta,
                    dpi,
                );
            } else {
                let old = self
                    .previous
                    .as_ref()
                    .filter(|prev| prev.dpi == dpi && prev.size == size);
                self.drawn = self.bands.render_bands(
                    &mut BufferMutRef::new(&mut self.rhs, w, h),
                    &mut copy,
                    &out.textures_delta,
                    dpi,
                    None,
                    old.map(|p| p.jobs.as_slice()),
                );
            }
            times[i] = now.elapsed().as_secs_f64() * 1000.;
        }
        if self.incremental {
            self.previous = self
                .drawn
                .filter(|_| Previous::reusable(&copy, &out.textures_delta))
                .map(|_| Previous {
                    size,
                    dpi,
                    jobs: copy,
                    image: None,
                    cursor: None,
                });
        }
        // 两个光栅器均已读取同一批增量。
        out.textures_delta.clear();
        if self.lhs != self.rhs {
            let mismatch = self
                .lhs
                .iter()
                .zip(&self.rhs)
                .position(|(a, b)| a != b)
                .unwrap();
            panic!(
                "光栅差异 {w}x{h} dpi={dpi} x={} y={} old={:?} new={:?}",
                mismatch % w,
                mismatch / w,
                self.lhs[mismatch],
                self.rhs[mismatch]
            );
        }
        times
    }
}

#[test]
fn seams_text_texture_and_gradient() {
    use egui::{Color32 as C, ColorImage, TextureOptions, pos2};
    let mut c = Compare::new();
    let image = ColorImage::from_rgba_unmultiplied(
        [256, 128],
        &image::load_from_memory(include_bytes!("../../examples/alpha-check.png"))
            .unwrap()
            .to_rgba8(),
    );
    let mut texture = c.ctx.load_texture("alpha", image, TextureOptions::LINEAR);
    for (i, dpi) in [1., 1.25, 1.5, 2., 1., 1.5].into_iter().enumerate() {
        let size = if i == 4 {
            [189, 155]
        } else {
            [1131 + i, 749 + i]
        };
        texture.set_partial(
            [4, 5],
            ColorImage::filled([11, 13], C::from_rgb(i as u8 * 41, 77, 114)),
            TextureOptions::LINEAR,
        );
        c.frame(size, dpi, i % 2, |ui| {
            let p = ui.painter();
            let area = ui.max_rect();
            let mut mesh = egui::Mesh::default();
            for (v, col) in [
                (area.left_top(), C::RED),
                (area.right_top(), C::BLUE),
                (area.left_bottom(), C::GREEN),
            ] {
                mesh.colored_vertex(v, col);
            }
            mesh.add_triangle(0, 1, 2);
            p.add(mesh);
            p.image(
                texture.id(),
                area.expand(22.43),
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                C::WHITE,
            );
            p.rect_filled(area.shrink(12.57), 19, C::from_black_alpha(116));
            p.line_segment([area.left_bottom(), area.right_top()], (4.5, C::WHITE));
            for row in 0..40 {
                p.text(
                    pos2(-0.25, row as f32 * 19.75),
                    egui::Align2::LEFT_TOP,
                    "画布 Aa 透明文字",
                    egui::FontId::proportional(23.),
                    C::WHITE,
                );
            }
        });
    }
}

/// 在实际纹理图集上对照原版 CPU 渲染。使用整数物理尺寸和局部 UV，
/// 让每行进入字形用的直接混合分支。奇数窗口宽度让下一行的对齐位置变化。
/// 同时检查每个矩形两侧的背景，避免两条路径都没画到的空测试通过。
#[test]
fn short_spans_match_registry() {
    use egui::{Color32 as C, TextureOptions, pos2};
    let mut c = Compare::new();
    let rgba = (0..64 * 16)
        .flat_map(|i| [250, 190, 135, (64 + i % 192) as u8])
        .collect::<Vec<_>>();
    let tex = c.ctx.load_texture(
        "short spans",
        egui::ColorImage::from_rgba_unmultiplied([64, 16], &rgba),
        TextureOptions::LINEAR,
    );
    let width = 1033;
    for (frame, dpi) in [1., 1.25, 1.5, 2.].into_iter().enumerate() {
        c.frame([width, 601], dpi, frame % 2, |ui| {
            let p = ui.painter();
            p.rect_filled(ui.max_rect(), 0, C::from_rgb(13, 24, 35));
            let mut mesh = egui::Mesh::with_texture(tex.id());
            for n in 1..=40 {
                let x = 15 + n % 8;
                let y = 14 * n;
                let dst = Rect::from_min_size(
                    pos2(x as f32 / dpi, y as f32 / dpi),
                    vec2(n as f32, 10.) / dpi,
                );
                let uv =
                    Rect::from_min_size(pos2(1. / 64., 1. / 16.), vec2(n as f32 / 64., 10. / 16.));
                mesh.add_rect_with_uv(dst, uv, C::from_rgba_unmultiplied(240, 155, 67, 179));
            }
            p.add(mesh);
        });
        for n in 1..=40 {
            let start = (14 * n + 4) * width + 15 + n % 8;
            let bg = c.rhs[start - 1];
            assert_eq!(bg, [13, 24, 35, 255]);
            assert_eq!(c.rhs[start + n], bg);
            assert!(
                c.rhs[start..start + n].iter().all(|p| *p != bg),
                "dpi={dpi} width={n}"
            );
        }
    }
}

/// 同时对照旧版逐点背景和独立光栅器。裁剪框故意落在非整数物理像素上，
/// 兼顾屏幕边缘和窗口内部，RGBA 的透明度也必须逐字节相同。
#[test]
fn grid_dpi_clip_and_subpixels() {
    use egui::{Color32, pos2};
    let mut old = Compare::new();
    let mut new = Compare::new();
    for dpi in [
        1., 1.25, 1.333, 1.375, 1.45, 1.5, 1.7, 1.75, 2., 2.25, 2.5, 3., 4.,
    ] {
        for i in 0..5 {
            for (batch, c) in [(false, &mut old), (true, &mut new)] {
                c.frame([1173, 637], dpi, i % 2, |ui| {
                    let area = ui.max_rect();
                    let clip = Rect::from_min_max(pos2(0., 0.37), area.max - vec2(9.8, 9.49) / dpi);
                    let p = ui.painter_at(clip);
                    p.rect_filled(area, 0, Color32::from_rgb(21, 23, 28));
                    let offset = vec2(i as f32 * 0.25, i as f32 * 0.3);
                    crate::canvas::grid(&p, area, offset, 17.38, batch);
                });
            }
            if let Some(k) = old.lhs.iter().zip(&new.rhs).position(|(a, b)| a != b) {
                panic!(
                    "网点不一致 dpi={dpi} phase={i} x={} y={} old={:?} new={:?}",
                    k % 1173,
                    k / 1173,
                    old.lhs[k],
                    new.rhs[k]
                );
            }
        }
    }
}

/// 单独放一个三角形，把随后的矩形对错开，使一对索引分处两个块。
/// 检查剪裁、跨块合并、尾部不足一块、反向绕序和低精度分支。
#[test]
fn rectangles_across_index_blocks() {
    use egui::{Color32, pos2};
    let mut c = Compare::new();
    for (i, left) in [-12., -4500.].into_iter().enumerate() {
        c.frame([1103, 719], 1., i, |ui| {
            let mut mesh = egui::Mesh::default();
            for p in [pos2(left, 20.), pos2(49., 130.), pos2(108., 20.)] {
                mesh.colored_vertex(p, Color32::RED);
            }
            mesh.add_triangle(0, 1, 2);
            for j in 0..173 {
                let p = pos2(42.25 + (j % 16) as f32 * 60., -23.8 + (j / 16) as f32 * 68.);
                mesh.add_colored_rect(
                    Rect::from_min_size(p, vec2(63.4, 78.6)),
                    Color32::from_white_alpha(121),
                );
            }
            ui.painter_at(ui.max_rect().shrink(3.4)).add(mesh);
        });
    }
}

#[test]
fn panning_canvas_matches_registry() -> Result<()> {
    let mut c = Compare::new();
    for doc in [
        crate::graph::parse(crate::SAMPLE)?,
        crate::probe::stress(100, true)?,
    ] {
        let mut app = App::new(doc, None, String::new());
        for i in 0..6 {
            app.animate(i as f32 * 0.457);
            c.frame([1373, 955], 1.5, i % 2, |ui| app.ui(ui));
        }
    }
    Ok(())
}

/// 显式指定目录时才读取本机工作流，否则仅测合成图。除了计时和结构计数不输出文档数据。
#[cfg(feature = "metrics")]
#[test]
fn fixed_raster_trace() -> Result<()> {
    let mut c = Compare::new();
    let (mut tour, mut app) = if let Some(path) = std::env::var_os("BETTER_CUI_WORKFLOW_TRACE") {
        let (t, a) = Tour::begin(Path::new(&path))?;
        (Some(t), a)
    } else {
        (
            None,
            App::new(crate::probe::stress(100, true)?, None, String::new()),
        )
    };
    loop {
        c.cached_frames = 0;
        let mut samples = [vec![], vec![]];
        for i in 0..18 {
            app.animate(i as f32 * 0.403);
            let times = c.frame([2160, 1350], 1.5, i % 2, |ui| app.ui(ui));
            if i >= 2 {
                for j in 0..2 {
                    samples[j].push(times[j]);
                }
            }
        }
        for t in &mut samples {
            t.sort_by(f64::total_cmp);
        }
        let [a, b] = samples;
        println!(
            "raster_exact=18 measured=16 tiled={} before_ms={:.3} after_ms={:.3} median_speedup={:.2}x",
            c.cached_frames,
            a[7],
            b[7],
            a[7] / b[7]
        );
        if std::env::var_os("BETTER_CUI_RASTER_GROUPS").is_some_and(|v| v == "1") {
            measure_groups(&mut c, &mut app);
        }
        if let Some(t) = &mut tour
            && t.advance(&mut app)?
        {
            continue;
        }
        break;
    }
    Ok(())
}

/// 使用相同输入分别驱动独立的截图和窗口实例。直接写入窗口时须丢弃 alpha，
/// RGB 必须与离屏 RGBA 一致，且不得在首帧另行分配同尺寸 CPU 缓冲区。
#[test]
fn packed_window_matches_offscreen_after_resize_and_overlay() -> Result<()> {
    for kind in 0..3 {
        let mut off = Cpu::new();
        let mut live = Cpu::new();
        let mut a = overlay_scene(&off, kind)?;
        let mut b = overlay_scene(&live, kind)?;
        let mut dst = Vec::new();
        for (i, [w, h]) in [
            [921, 610],
            [917, 611],
            [643, 397],
            [1139, 701],
            [1139, 701],
            [1139, 701],
            [1139, 701],
            [1139, 701],
            [1139, 701],
        ]
        .into_iter()
        .enumerate()
        {
            let input = RawInput {
                time: Some(i as f64 * 0.42),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32))),
                ..Default::default()
            };
            // 相同分辨率下交替进入和离开查看器、遮罩。旧缓冲区仍保留了上一帧
            // 后合成的结果，不能拿它当作纯画布网格的光栅化结果。
            if i == 5 || i == 7 {
                let next = if i == 5 { 0 } else { kind };
                a = overlay_scene(&off, next)?;
                b = overlay_scene(&live, next)?;
            }
            live.preserved = i >= 4;
            dst.resize(w * h, u32::MAX);
            off.frame(&mut a, input.clone(), [w, h], None, None);
            live.frame(&mut b, input, [w, h], Some(&mut dst), None);
            assert_eq!(live.pixels.capacity(), 0);
            for (idx, (&[r, g, b, _], word)) in off.pixels.iter().zip(&dst).enumerate() {
                assert_eq!(
                    *word,
                    u32::from_be_bytes([0, r, g, b]),
                    "场景 {kind} 帧 {i} 像素 {idx}"
                );
            }
        }
    }
    Ok(())
}

/// 超大网格的可见区域横跨多个瓦片行。中途改变尺寸、图元顺序、透明度和可见性，
/// 既检查整块缓存复用，也覆盖边缘不足一个瓦片以及从缓存切回直绘的情形。
#[test]
fn oversized_clipped_layers_survive_cache_transitions() {
    use egui::{Color32 as C, pos2};
    let mut c = Compare::new();
    for i in 0..12 {
        let size = if i <= 5 { [829, 651] } else { [959, 735] };
        c.frame(size, 1.25, i % 2, |ui| {
            let p = ui.painter();
            let area = ui.max_rect();
            let y = area.center().y;
            let end = if i == 3 || i == 10 { 410. } else { 14000. };
            let paint = || {
                p.rect_filled(
                    area.shrink(9.6),
                    17,
                    C::from_rgba_unmultiplied(181, 112, 160, 120),
                );
            };
            if i < 4 {
                paint();
            }
            p.line_segment([pos2(5.25, y), pos2(end, y + 218.)], (6., C::LIGHT_BLUE));
            for row in 0..17 {
                let r = Rect::from_min_size(
                    pos2(row as f32 * 28., 23. + row as f32 * 15.),
                    vec2(268., 177.),
                );
                p.with_clip_rect(r).rect_filled(
                    r,
                    12,
                    C::from_black_alpha(if i == 7 { 50 } else { 110 }),
                );
            }
            if i >= 4 && i != 8 {
                paint();
            }
        });
    }
    assert_eq!(c.cached_frames, 10);
}

/// 对顶层图元按几何类型抽样。曲线组也含直线和短曲线展开的路径，矩形组含背景和
/// 网格点。每次都清空独立画面，耗时适合在同一组内比较，不能相加作为整帧时间。
#[cfg(feature = "metrics")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Rect,
    Text,
    Line,
    Other,
}
#[cfg(feature = "metrics")]
impl Kind {
    fn of(shape: &egui::Shape) -> Self {
        use egui::Shape;
        match shape {
            Shape::Rect(_) => Self::Rect,
            Shape::Text(_) => Self::Text,
            Shape::LineSegment { .. }
            | Shape::Path(_)
            | Shape::CubicBezier(_)
            | Shape::QuadraticBezier(_) => Self::Line,
            _ => Self::Other,
        }
    }
}

#[cfg(feature = "metrics")]
fn measure_groups(c: &mut Compare, app: &mut App) {
    for kind in [Kind::Rect, Kind::Text, Kind::Line, Kind::Other] {
        c.only = Some(kind);
        let mut old = [0.; 7];
        let mut new = [0.; 7];
        for i in 0..7 {
            app.animate(i as f32 * 0.94);
            [old[i], new[i]] = c.frame([2160, 1350], 1.5, i % 2, |ui| app.ui(ui));
        }
        old.sort_by(f64::total_cmp);
        new.sort_by(f64::total_cmp);
        println!("group={kind:?} exact=7 p50_ms={:.3}/{:.3}", old[3], new[3]);
    }
    c.only = None;
}

/// 走真实窗口使用的输入事件与绘制层，留下一张可核对选区颜色和滚动框位置的合成截图。
#[test]
fn inline_text_probe_frame_and_selection() -> Result<()> {
    let mut cpu = Cpu::new();
    let mut app = App::new(
        crate::graph::parse(include_str!("../../examples/prompts.json"))?,
        None,
        String::new(),
    );
    app.text_probe = Some(0);
    for step in 0..25 {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            time: Some(step as f64 / 30.),
            ..Default::default()
        };
        app.text_probe_input(&mut input)?;
        cpu.frame(&mut app, input, [1440, 900], None, None);
    }
    app.verify_probe()?;
    // 截图固定写入项目的 target/。使用外部 CARGO_TARGET_DIR 构建时，
    // Cargo 不会创建这里的目录，单独运行本测试也必须能够导出。
    std::fs::create_dir_all("target")?;
    cpu.snapshot(&mut app, Some(Path::new("target/inline-selection.png")))?;
    Ok(())
}

/// 交替运行完整光栅化和增量窗口。依次覆盖透明叠放、不同裁剪框、图元删除、
/// 字形图集更新、同编号纹理换图和离屏移动，不能只检查屏幕中间的几个像素。
#[test]
fn retained_rows_match_independent_renderer() {
    use egui::{Color32 as C, ColorImage, TextureOptions, pos2};
    let mut c = Compare::new();
    c.incremental = true;
    let mut texture = c.ctx.load_texture(
        "retained",
        ColorImage::filled([24, 24], C::YELLOW),
        TextureOptions::LINEAR,
    );
    let size = [1031, 719];
    let mut identical = 0;
    let mut partial = 0;
    let mut supported = false;
    for i in 0..38 {
        if i == 15 {
            texture.set(
                ColorImage::filled([24, 24], C::GREEN),
                TextureOptions::LINEAR,
            );
        }
        c.frame(size, 1.25, i % 2, |ui| {
            let area = ui.max_rect();
            let p = ui.painter();
            p.rect_filled(area, 0, C::from_rgb(21, 22, 23));
            let r = Rect::from_min_size(pos2(14., 11.), vec2(92., 45.));
            p.with_clip_rect(r).image(
                texture.id(),
                r,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                C::WHITE,
            );
            if !(10..13).contains(&i) {
                let y = match i {
                    0..=5 => 110.,
                    6..=9 => 370.,
                    13..=18 => 290.,
                    19..=27 => 47.2 * (i - 19) as f32 - 15.,
                    _ => 553.7,
                };
                let a = Rect::from_min_size(pos2(22.4, y), vec2(412., 64.7));
                let clip = if i == 8 { a.shrink(11.) } else { a };
                let p = p.with_clip_rect(clip.intersect(area));
                p.rect_filled(a, 17, C::from_black_alpha(if i == 4 { 175 } else { 64 }));
                p.line_segment([a.left_top(), a.right_bottom()], (3.4, C::LIGHT_BLUE));
                p.text(
                    a.center(),
                    egui::Align2::CENTER_CENTER,
                    if i == 17 { "玻璃" } else { "晴空" },
                    egui::FontId::proportional(16.),
                    C::WHITE,
                );
            }
            p.with_clip_rect(area.shrink(3.)).rect_filled(
                Rect::from_min_size(pos2(84., 381.), vec2(169., 62.)),
                10,
                C::from_rgba_unmultiplied(255, 80, 22, 118),
            );
        });
        if let Some(drawn) = c.drawn {
            supported = true;
            identical += usize::from(drawn == 0);
            partial += usize::from(drawn > 0 && drawn < size[1]);
            if i == 0 {
                assert_eq!(drawn, size[1]);
            } else if i == 15 {
                // 同一编号换图只影响两个裁剪面板中的上方预览。
                assert!(drawn > 0 && drawn < size[1]);
            }
        }
    }
    if supported {
        assert!(
            identical >= 5 && partial >= 5,
            "identical={identical} partial={partial}"
        );
    }
    println!("retained_renderer_exact=38 identical={identical} partial={partial}");
}

/// 分别驱动两个独立窗口上下文，强制完整绘制的实例每帧都收到未初始化缓冲区。
/// 另一实例保留上帧像素，偶尔模拟系统换缓冲区；任何误复用都会在 RGB 比较中暴露。
#[test]
fn retained_window_selection_resize_and_unknown_age() -> Result<()> {
    fn setup() -> Result<(Cpu, App)> {
        let mut a = App::new(
            crate::graph::parse(include_str!("../../examples/prompts.json"))?,
            None,
            String::new(),
        );
        a.text_probe = Some(0);
        Ok((Cpu::new(), a))
    }
    let (mut full, mut a) = setup()?;
    let (mut live, mut b) = setup()?;
    let mut expected = Vec::new();
    let mut dst = Vec::new();
    let mut totals = [0usize; 3];
    let mut partial = 0;
    let mut clocks = [vec![], vec![]];
    for step in 0..52 {
        let [w, h] = if step < 34 { [1440, 900] } else { [1441, 903] };
        let dpi = if step < 43 { 1. } else { 1.125 };
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(w as f32, h as f32) / dpi,
            )),
            time: Some(step as f64 / 30.),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(dpi);
        a.text_probe_input(&mut input)?;
        let mut second = input.clone();
        second.events.clear();
        b.text_probe_input(&mut second)?;
        expected.resize(w * h, 0);
        expected.fill(u32::MAX);
        dst.resize(w * h, 0);
        live.preserved = step != 0 && step != 26;
        if !live.preserved {
            dst.fill(0xdeadbeef);
        }
        for n in [step % 2, 1 - step % 2] {
            let start = Instant::now();
            if n == 0 {
                full.frame(&mut a, input.clone(), [w, h], Some(&mut expected), None);
            } else {
                live.frame(&mut b, second.clone(), [w, h], Some(&mut dst), None);
            }
            if step >= 6 {
                clocks[n].push(start.elapsed().as_micros());
            }
        }
        if let Some(offset) = expected.iter().zip(&dst).position(|(p, q)| p != q) {
            panic!("第 {step} 帧残影 x={} y={}", offset % w, offset / w);
        }
        assert_eq!(full.refreshed, h);
        if [0, 26, 34, 43].contains(&step) {
            assert_eq!(live.refreshed, h);
        }
        totals[0] += live.refreshed;
        totals[1] += h;
        totals[2] += w * h;
        partial += usize::from(live.refreshed > 0 && live.refreshed < h);
    }
    a.verify_probe()?;
    b.verify_probe()?;
    if live.previous.is_some() {
        assert!(partial > 0);
    }
    let median = clocks.map(|mut samples| {
        samples.sort_unstable();
        samples[samples.len() / 2]
    });
    println!(
        "retained_window_exact=52 pixels={} partial={partial} drawn={} total={} full_us={} incremental_us={}",
        totals[2], totals[0], totals[1], median[0], median[1]
    );
    Ok(())
}

/// 和原生窗口共用 CPU 帧入口。每张图先稳定布局，再移动指针、悬停和缩放平移。
/// 两边使用独立的应用实例和字体纹理，交替决定先后次序。原文件只读，只记录序号。
#[cfg(feature = "metrics")]
#[test]
fn retained_workflow_window_trace() -> Result<()> {
    let Some(path) = std::env::var_os("BETTER_CUI_WORKFLOW_TRACE") else {
        return Ok(());
    };
    let (mut left, mut a) = Tour::begin(Path::new(&path))?;
    let (mut right, mut b) = Tour::begin(Path::new(&path))?;
    let mut full = Cpu::new();
    let mut live = Cpu::new();
    // 逐点背景与完整扫描作为同机基线。相机阶段两边都刷新全窗，没有复用旧像素。
    full.ctx
        .data_mut(|d| d.insert_temp(egui::Id::unique("reference_grid"), true));
    full.raster = full.raster.with_block_index(false);
    let [w, h] = [2160, 1350];
    let mut dst = vec![0u32; w * h];
    let mut expected = dst.clone();
    let mut timing: [[Vec<u128>; 2]; 3] = Default::default();
    let mut counts = [[0usize; 4]; 3];
    let mut motion = [Vec::new(), Vec::new()];
    let mut frame = 0;
    loop {
        for step in 0..23 {
            let phase = match step {
                0..=3 => None,
                4..=9 => Some(0),
                10..=16 => Some(1),
                _ => Some(2),
            };
            let mut input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
                time: Some(frame as f64 * 0.066),
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(1.5);
            if step == 0 {
                input.events.push(egui::Event::PointerGone);
            }
            if phase == Some(1) {
                let t = (step - 10) as f32;
                let pos = if t == 0. {
                    egui::pos2(160., 22.)
                } else {
                    egui::pos2(70. + t * 173., 178. + t * 76.)
                };
                input.events.push(egui::Event::PointerMoved(pos));
            } else if phase == Some(2) {
                let t = step as f32 * 0.365;
                a.animate(t);
                b.animate(t);
            }
            live.preserved = frame != 0;
            expected.fill(0xdeadbeef);
            for n in [frame % 2, 1 - frame % 2] {
                let mut timer = (phase == Some(2)).then(FrameTimer::start);
                let start = Instant::now();
                if n == 0 {
                    full.frame(
                        &mut a,
                        input.clone(),
                        [w, h],
                        Some(&mut expected),
                        timer.as_mut(),
                    );
                } else {
                    live.frame(
                        &mut b,
                        input.clone(),
                        [w, h],
                        Some(&mut dst),
                        timer.as_mut(),
                    );
                }
                if let Some(p) = phase {
                    timing[p][n].push(start.elapsed().as_micros());
                    if let Some(timer) = timer {
                        motion[n].push((
                            frame,
                            if n == 0 { full.tiled } else { live.tiled },
                            timer.cpu_stages(),
                        ));
                    }
                }
            }
            // 每次切图都会重新布局，确认小地图实际参与两路像素对照。
            assert!(a.minimap.last_panel.is_some() && b.minimap.last_panel.is_some());
            if let Some(offset) = expected.iter().zip(&dst).position(|(p, q)| p != q) {
                anyhow::bail!("帧 {frame} 行复用不一致 x={} y={}", offset % w, offset / w);
            }
            if let Some(p) = phase {
                counts[p][0] += usize::from(live.refreshed == 0);
                counts[p][1] += usize::from(live.refreshed > 0 && live.refreshed < h);
                counts[p][2] += live.refreshed;
                counts[p][3] += h;
                if p == 2 {
                    assert_eq!(live.refreshed, h);
                }
            }
            frame += 1;
        }
        let more = left.advance(&mut a)?;
        assert_eq!(more, right.advance(&mut b)?);
        if !more {
            break;
        }
    }
    for (path, motion) in ["full", "retained"].into_iter().zip(&mut motion) {
        // 对每段分别取分位数，避免误把各阶段的 P95 之和当作整帧 P95。
        for (i, name) in ["ui", "tessellate", "raster_pack", "composite"]
            .iter()
            .enumerate()
        {
            motion.sort_unstable_by_key(|(_, _, stages)| stages[i]);
            let pct = |p: usize| motion[(motion.len() * p).div_ceil(100) - 1].2[i];
            println!(
                "camera_stage={name} path={path} p50_us={} p95_us={}",
                pct(50usize),
                pct(95)
            );
        }
        motion.sort_unstable_by_key(|(_, _, stages)| std::cmp::Reverse(stages.iter().sum::<u64>()));
        for (frame, tiled, stages) in motion.iter().take(10) {
            println!("camera_slow path={path} frame={frame} tiled={tiled} stages_us={stages:?}");
        }
    }
    println!("retained_workflow_exact={frame} pixels={}", frame * w * h);
    for (i, group) in timing.iter_mut().enumerate() {
        for (n, times) in group.iter_mut().enumerate() {
            times.sort_unstable();
            // 仅增量实例有复用。两条路径各自报告实际重绘量。
            let [kept, partial, drawn, total] = if n == 0 {
                [0, 0, counts[i][3], counts[i][3]]
            } else {
                counts[i]
            };
            println!(
                "phase={} path={} frames={} p50_us={} p95_us={} kept={kept} partial={partial} drawn={drawn} total={total}",
                ["steady", "pointer", "camera"][i],
                ["full", "retained"][n],
                times.len(),
                times[times.len() / 2],
                times[(times.len() * 95).div_ceil(100) - 1]
            );
        }
    }
    Ok(())
}

/// 窗口复用的网格和纹理 ID 不变时，仍必须提交更新后的像素。使用高度 270 的
/// 紧凑采样器检查自动扩容，并验证整个过程没有写入工作流。
#[test]
fn live_sampler_repaint_changes_cached_pixels() -> Result<()> {
    let mut cpu = Cpu::new();
    let graph = crate::graph::parse(crate::probe::inference::GRAPH)?;
    let mut app = App::new(graph.clone(), None, String::new());
    let mut buffer = vec![0; 1440 * 900];
    let mut old = None;
    for (i, color) in [0x13c072_u32, 0xed0533, 0x61baf9].into_iter().enumerate() {
        let [_, r, g, b] = color.to_be_bytes();
        let pixels = egui::ColorImage::filled([128, 96], egui::Color32::from_rgb(r, g, b));
        app.event(
            &cpu.ctx,
            crate::backend::Event::Live("3".into(), pixels.into(), true),
        );
        for step in 0..2 {
            cpu.preserved = i > 0 || step > 0;
            cpu.frame(
                &mut app,
                RawInput {
                    time: Some((i * 2 + step) as f64 * 0.13),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
                    ..Default::default()
                },
                [1440, 900],
                Some(&mut buffer),
                None,
            );
            if i > 0 || step > 0 {
                assert!(
                    buffer.iter().filter(|&&x| x == color).count() > 5000,
                    "采样器中没有显示新帧"
                );
                if let Some(previous) = old {
                    assert!(!buffer.contains(&previous));
                }
            }
        }
        old = Some(color);
        assert_eq!(graph, app.doc);
    }
    Ok(())
}

/// 在同一节点交替绘制整批缩略图和单图，按钮及旧缩略图不应残留。
#[test]
fn batch_grid_frames() -> Result<()> {
    compare_wires("batch_grid", App::batch_grid_example)
}

/// 蓝图的子图编号每次独立生成，显示和重绘应与内部 UUID 无关。
#[test]
fn blueprint_frames() -> Result<()> {
    compare_wires("blueprint", || {
        App::blueprint_example(serde_json::json!({"EmptyImage":{}}))
    })
}

/// 外观选框、彩色图标与保存时的整栏重排均应与完整重绘一致。
#[test]
fn shelf_folder_frames() -> Result<()> {
    compare_wires("folders", || {
        App::folder_example(serde_json::json!({"EmptyImage":{
            "name":"EmptyImage","category":"image","input":{"required":{}},"output":["IMAGE"]
        }}))
    })
}

/// 预览跟随指针覆盖旧节点，取消和撤销后不能残留半透明的标题或网格。
#[test]
fn shelf_full_and_retained_frames() -> Result<()> {
    compare_wires("shelf", || {
        App::shelf_example(serde_json::json!({"EmptyImage":{
            "name":"EmptyImage","category":"image","input":{"required":{"width":["INT",{"default":512}]}},
            "output":["IMAGE"],"display_name":"Empty Image"
        }}))
    })
}

/// H、V 切换会改变状态栏宽度。确认平移和框选时的局部重绘不留下旧文字。
#[test]
fn hand_full_and_retained_frames() -> Result<()> {
    compare_wires("hand", App::hand_example)
}

/// 走原生 RawInput 过滤器，同时检查触点序列、视口终值及缓存行的颜色。
#[test]
fn pinch_full_and_retained_frames() -> Result<()> {
    compare_wires("pinch", App::pinch_example)
}

/// 两份窗口使用相同输入，一份每帧完整重绘，另一份复用前帧缓冲区。
/// 逐帧比较覆盖指针跟随、端口吸附、文字提示、释放与撤销，检查旧曲线是否残留。
#[test]
fn primitive_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("primitive", App::primitive_example)
}

#[test]
fn relink_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("relink", App::relink_example)
}
#[test]
fn stacked_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("stacked", App::stacked_example)
}
#[test]
fn legacy_route_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("legacy_route", App::legacy_route_example)
}
#[test]
fn reroute_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("reroute", App::reroute_example)
}
#[test]
fn layout_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("layout", App::layout_example)
}
#[test]
fn floating_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("floating", App::floating_example)
}
#[test]
fn lora_list_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("lora_list", App::lora_list_example)
}
#[test]
fn trigger_wheel_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("trigger", App::trigger_example)
}
#[test]
fn failure_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("failure", App::failure_example)
}
#[test]
fn instance_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("instance", App::instance_example)
}
#[test]
fn clipboard_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("clipboard", App::clipboard_example)
}
#[test]
fn unpack_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("unpack", App::unpack_example)
}
#[test]
fn fanout_full_and_retained_frames() -> anyhow::Result<()> {
    compare_wires("fanout", App::fanout_example)
}
fn compare_wires(name: &str, example: fn() -> anyhow::Result<App>) -> anyhow::Result<()> {
    let mut full = Cpu::new();
    let mut cached = Cpu::new();
    let mut a = example()?;
    let mut b = example()?;
    let size = [1440, 900];
    let mut partial = 0;
    // 必须提供窗口格式的缓冲区，离屏 RGBA 截图不走窗口保留行路径。
    let mut lhs = vec![0u32; size[0] * size[1]];
    let mut rhs = lhs.clone();
    // 排列、四角缩放、适应内容和嵌套分组拖动要覆盖十轮。分线点回放包含两个方向的手柄及端口，
    // 剪贴板要运行到第四轮才会粘贴混合选区。总帧数均含四帧预热。
    let frames = match name {
        "layout" => 324,
        "reroute" | "stacked" | "clipboard" => 132,
        _ => 68,
    };
    for frame in 0..frames {
        for (cpu, app, keep, buffer) in [
            (&mut full, &mut a, false, &mut lhs),
            (&mut cached, &mut b, true, &mut rhs),
        ] {
            let mut raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
                time: Some(frame as f64 / 60.),
                ..Default::default()
            };
            app.relink_input(&mut raw)?;
            cpu.preserved = keep && frame > 0;
            cpu.frame(app, raw, size, Some(buffer), None);
        }
        partial += usize::from(cached.refreshed < 900);
        assert!(lhs == rhs, "改线第 {frame} 帧有残留");
        if (name == "relink" && (frame == 26 || frame == 58))
            || (name == "instance" && frame == 8)
            || (name == "trigger" && frame == 24)
            || (name == "lora_list" && frame == 21)
            || (name == "failure" && matches!(frame, 8 | 13))
        {
            // 只在确实需要写 PNG 时创建目录，不能依赖其它用例先产生截图。
            std::fs::create_dir_all("target")?;
            let path = if name == "lora_list" {
                "target/listui-move.png"
            } else if name == "trigger" {
                "target/weightlm-popup.png"
            } else if name == "failure" && frame == 8 {
                "target/failure-menu.png"
            } else if name == "failure" {
                "target/failure-input.png"
            } else if name == "instance" {
                "target/instance-menu.png"
            } else if frame == 26 {
                "target/relink-shift.png"
            } else {
                "target/relink-body.png"
            };
            let rgb: Vec<u8> = lhs
                .iter()
                .flat_map(|word| {
                    let [_, r, g, b] = word.to_be_bytes();
                    [r, g, b]
                })
                .collect();
            image::save_buffer_with_format(
                path,
                &rgb,
                1440,
                900,
                image::ColorType::Rgb8,
                image::ImageFormat::Png,
            )?;
        }
    }
    a.verify_relink_probe()?;
    b.verify_relink_probe()?;
    assert!(partial > 0, "没有覆盖窗口保留行路径");
    println!("{name}_exact={frames} partial={partial}");
    Ok(())
}

/// 用同一个窗口缓冲连续画短、长、短三种进度，检查脏区刷新既能增长也能
/// 擦掉上一帧的尾巴。固定色卡用于识别预览区域，不依赖本机模型或用户图片。
#[test]
fn progress_pixels_reset_on_finish() -> Result<()> {
    use crate::{backend::Event, canvas::EXECUTION_FILL, graph, probe::inference};
    use egui::{Color32, ColorImage};
    let fixture = graph::parse(include_str!("../../scripts/compat/checkpoint.json"))?;
    let doc = inference::pack_sample(&fixture, true)?;
    let mut cpu = Cpu::new();
    let mut app = App::new(doc.clone(), None, String::new());
    let mut chart = ColorImage::filled([512, 384], Color32::BLACK);
    for (i, px) in chart.pixels_mut().iter_mut().enumerate() {
        let u = (i % 512) as f32 / 511.;
        let v = (i / 512) as f32 / 383.;
        *px = Color32::from_rgb(
            (36. + 190. * u) as u8,
            (88. + 130. * v) as u8,
            (197. - 74. * u * v) as u8,
        );
    }
    app.event(&cpu.ctx, Event::Live("11:12:3".into(), chart.into(), true));
    // 只数连续的实心横线，排除抗锯齿文字以及不相邻的同色像素。
    let width = |cpu: &Cpu| {
        cpu.pixels
            .chunks_exact(1440)
            .flat_map(|row| {
                row.split(|c| *c != EXECUTION_FILL.to_array())
                    .map(|r| r.len())
            })
            .max()
            .unwrap_or_default()
    };
    let mut widths = vec![];
    // 节点可能重启。底栏 2/6 的全图进度应保持，不随当前节点在 25% 和 75% 间回退。
    app.event(
        &cpu.ctx,
        Event::Overall(Some(crate::backend::overall::Snapshot {
            done: 2,
            total: 6,
        })),
    );
    for fraction in [0.25, 0.75, 0.25] {
        // 同一帧的底栏应显示计数和节点级估算。最后退回第一阶段时清掉旧时间。
        let counts = crate::backend::steps::Counts {
            value: (fraction * 8.) as u32,
            total: 8,
            remaining: (fraction == 0.75).then_some(87),
        };
        app.event(
            &cpu.ctx,
            Event::Progress("11:12:3".into(), fraction, Some(counts)),
        );
        let path = std::env::var_os("BETTER_CUI_PROGRESS_CASES")
            .map(|p| Path::new(&p).join("progress.png"));
        cpu.snapshot(
            &mut app,
            if fraction == 0.75 {
                path.as_deref()
            } else {
                None
            },
        )?;
        widths.push(width(&cpu));
    }
    app.event(&cpu.ctx, Event::Finished("完成".into()));
    cpu.snapshot(&mut app, None)?;
    widths.push(width(&cpu));
    println!("progress_pixels={widths:?}");
    assert!(widths[0] > 40 && widths[1].abs_diff(3 * widths[0]) <= 4);
    assert_eq!(widths[0], widths[2]);
    assert_eq!(widths[3], 0);
    assert_eq!(app.doc, doc);
    Ok(())
}

fn overlay_scene(cpu: &Cpu, kind: usize) -> Result<App> {
    use crate::{backend, graph, mask};
    let mut app = App::new(
        graph::parse(if kind == 1 {
            crate::MASK
        } else {
            crate::SAMPLE
        })?,
        None,
        String::new(),
    );
    if kind == 1 {
        app.mask = Some(Box::new(mask::Editor::demo(app.doc["nodes"][0].clone())));
    } else if kind == 2 {
        app.event(
            &cpu.ctx,
            backend::Event::Live(
                "6".into(),
                backend::decode(include_bytes!("../../examples/alpha-check.png"))?.into(),
                false,
            ),
        );
        app.open_viewer()?;
    }
    Ok(app)
}

/// 用相同的原生输入比较离屏 RGBA 与真实窗口打包。跨带移动笔刷后让指针离开，
/// 然后转动画布并绘制，最后模拟窗口缓冲丢失，检查新旧轮廓和笔迹的失效。
#[test]
fn overlay_retained_cursor_and_fresh_pixels() -> Result<()> {
    let mut checked = 0;
    for kind in [1, 2] {
        let mut off = Cpu::new();
        let mut live = Cpu::new();
        let mut a = overlay_scene(&off, kind)?;
        let mut b = overlay_scene(&live, kind)?;
        let [w, h] = [1801, 1127];
        let mut dst = vec![0; w * h];
        let mut kept = 0;
        let mut moved = 0;
        let mut drawn = 0;
        for step in 0..34 {
            let dpi = if step < 18 { 1.25 } else { 1.5 };
            let mut input = RawInput {
                time: Some(step as f64 * 0.2),
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    vec2(w as f32, h as f32) / dpi,
                )),
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(dpi);
            match step {
                6..=14 => input.events.push(egui::Event::PointerMoved(egui::pos2(
                    634.5,
                    201.25 + (step - 6) as f32 * 58.75,
                ))),
                15 => input.events.push(egui::Event::PointerGone),
                21..=30 if kind == 1 => {
                    for app in [&mut a, &mut b] {
                        app.mask
                            .as_mut()
                            .unwrap()
                            .animate((step - 20) as f32 * 0.71);
                    }
                }
                _ => {}
            }
            live.preserved = step != 0 && step != 32;
            if !live.preserved {
                dst.fill(0xdeadbeef)
            }
            off.frame(&mut a, input.clone(), [w, h], None, None);
            live.frame(&mut b, input, [w, h], Some(&mut dst), None);
            assert!(live.pixels.is_empty());
            if [0, 18, 32].contains(&step) {
                assert_eq!(live.refreshed, h)
            }
            if let Some(at) = dst
                .iter()
                .zip(&off.pixels)
                .position(|(&word, &[r, g, b, _])| word != u32::from_be_bytes([0, r, g, b]))
            {
                panic!("overlay {kind} step {step} pixel {},{}", at % w, at / w);
            }
            checked += w * h;
            kept += usize::from(live.refreshed == 0);
            if (6..=14).contains(&step)
                && live.previous.as_ref().is_some_and(|p| p.cursor.is_some())
            {
                moved += usize::from(live.refreshed > 0 && live.refreshed < h);
            }
            if (21..=30).contains(&step) && live.refreshed == h {
                drawn += 1;
            }
        }
        // 线程池不可用时退回全帧串行，像素仍需精确匹配。
        if live.previous.is_some() {
            assert!(kept > 0);
            if kind == 1 {
                assert!(moved > 0);
                assert_eq!(drawn, 10);
            }
        }
        println!(
            "overlay_scene={kind} frames=34 reused={kept} cursor_partial={moved} animation_full={drawn}"
        );
    }
    println!("overlay_exact=68 pixels={checked} changed=0");
    Ok(())
}

/// 用端口名称与颜色都不同的两张图，直接比较被遮挡的目标区域。
/// 只看文档中是否连线不能检出端口画在前景节点上方的错误。
#[test]
fn occlusion_port_pixels_are_behind_the_front_node() -> Result<()> {
    use serde_json::json;
    let scene = |covered: bool, changed: bool, overview: bool| -> Result<Vec<[u8; 4]>> {
        let mut doc = crate::graph::parse(include_str!("../../examples/floating.json"))?;
        let mut node = doc["nodes"][0].clone();
        node["outputs"][0]["links"] = json!([]);
        node["outputs"][0]["name"] = json!(if changed { "ALPHA" } else { "IMAGE" });
        node["outputs"][0]["type"] = json!(if changed { "MASK" } else { "IMAGE" });
        let cover = crate::notes::create("Note", [105., -30.]);
        let mut anchor = crate::notes::create("Note", [if overview { 4000. } else { 650. }, 200.]);
        anchor["id"] = json!(3);
        doc = json!({"nodes":[node,anchor],"links":[],"version":0.4});
        if covered {
            crate::graph::insert(&mut doc, cover)?;
        }
        let mut app = App::new(doc, None, String::new());
        let mut cpu = Cpu::new();
        cpu.snapshot(&mut app, None)?;
        let (offset, z) = app.camera();
        assert_eq!(z < 5. / 14., overview);
        let center = egui::pos2(222., 15.) * z + offset;
        let mut sample = Vec::new();
        for y in (center.y - 10. * z) as usize..=(center.y + 10. * z) as usize {
            let left = (center.x - 73. * z) as usize;
            let right = (center.x + 8. * z) as usize;
            sample.extend_from_slice(&cpu.pixels[y * 1440 + left..=y * 1440 + right]);
        }
        Ok(sample)
    };
    for overview in [false, true] {
        for covered in [false, true] {
            let a = scene(covered, false, overview)?;
            let b = scene(covered, true, overview)?;
            let different = a.iter().zip(&b).filter(|(a, b)| a != b).count();
            assert!(a.len() == b.len() && !a.is_empty());
            assert_eq!(different == 0, covered);
            println!(
                "occlusion_pixels overview={overview} covered={covered} pixels={} changed={different}",
                a.len()
            );
        }
    }
    Ok(())
}

/// 人工移动指针，验证屏幕像素在静止、接近、命中和移开四种状态间切换。
/// 两个方向都使用原版独立测得的偏移，避免绘制和测试共享错误坐标。
#[test]
fn occlusion_hover_appears_and_clears() -> Result<()> {
    check_hover(
        "occlusion",
        include_str!("../../examples/floating.json"),
        [(440., 24., 1.), (425., 250., -1.)],
    )
}

/// 两枚手柄中心相距 14.7，两者的可见圆环互不覆盖，指针却同时落在
/// 两个热区。直接取光栅结果，检测“接线正确但两边都点亮”的回归。
#[test]
fn reroute_opposing_pixels() -> Result<()> {
    for flip in [false, true] {
        let mut doc = crate::graph::parse(include_str!("../../examples/floating.json"))?;
        doc["extra"]["reroutes"][2]["pos"] = serde_json::json!([488., 24.]);
        if flip {
            doc["floatingLinks"].as_array_mut().unwrap().reverse();
        }
        let mut app = App::new(doc, None, String::new());
        let mut cpu = Cpu::new();
        cpu.snapshot(&mut app, None)?;
        let (offset, z) = app.camera();
        let at = |x| egui::pos2(x, 24.) * z + offset;
        for frame in 0..3 {
            let raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
                time: Some(1. + frame as f64 / 60.),
                events: vec![egui::Event::PointerMoved(at(464.))],
                ..Default::default()
            };
            cpu.frame(&mut app, raw, [1440, 900], None, None);
        }
        let lit = [456.65, 471.35].map(|x| {
            let p = at(x);
            cpu.pixels[p.y as usize * 1440 + p.x as usize] == [111, 173, 235, 255]
        });
        assert_eq!(lit, [!flip, flip]);
    }
    println!("opposing_pixels orders=2 active=single");
    Ok(())
}

#[test]
fn reroute_hover_appears_and_clears() -> Result<()> {
    check_hover(
        "reroute",
        include_str!("../../examples/reroute-branches.json"),
        [(325., 110., -1.), (325., 110., 1.)],
    )
}

fn check_hover(name: &str, workflow: &str, locations: [(f32, f32, f32); 2]) -> Result<()> {
    let mut app = App::new(crate::graph::parse(workflow)?, None, String::new());
    let mut cpu = Cpu::new();
    cpu.snapshot(&mut app, None)?;
    let (offset, z) = app.camera();
    let mut clock = 1.;
    for (x, y, sign) in locations {
        let mut sample = |delta: f32| {
            let p = egui::pos2(x + delta * sign, y) * z + offset;
            for _ in 0..2 {
                clock += 0.05;
                let raw = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
                    time: Some(clock),
                    events: vec![egui::Event::PointerMoved(p)],
                    ..Default::default()
                };
                cpu.frame(&mut app, raw, [1440, 900], None, None);
            }
            if name == "reroute"
                && sign < 0.
                && delta == 16.65
                && std::env::var("BETTER_CUI_FORK_EXPORT").as_deref() == Ok("1")
            {
                image::save_buffer(
                    "target/fork-view.png",
                    cpu.pixels.as_flattened(),
                    1440,
                    900,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
            let tip = egui::pos2(x + 16.65 * sign, y) * z + offset;
            cpu.pixels[tip.y as usize * 1440 + tip.x as usize]
        };
        let idle = sample(44.);
        let outline = sample(32.);
        let active = sample(16.65);
        let restored = sample(44.);
        assert_ne!(idle, outline);
        assert_ne!(active, outline);
        assert_eq!(active, [111, 173, 235, 255]);
        assert_eq!(idle, restored);
    }
    println!("{name}_hover directions=2 idle=match outline=match active=match cleared=match");
    Ok(())
}

impl Cpu {
    /// 使用隔离服务的返回像素回放底栏菜单。上一帧提供按钮位置，
    /// 菜单展开后停止注入事件，推进 UI 时钟至淡入结束再截图。
    pub(crate) fn menu_snapshot(&mut self, app: &mut App, path: &str) -> anyhow::Result<()> {
        for frame in 0..9 {
            let mut raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
                time: Some(frame as f64 / 60.),
                ..Default::default()
            };
            app.relink_input(&mut raw)?;
            self.frame(app, raw, [1440, 900], None, None);
        }
        self.snapshot(app, Some(Path::new(path)))
    }
}

/// 按真实事件顺序绘制副本的每一步，避免只在最后一张静态图检查显存。
#[cfg(all(windows, feature = "metrics"))]
#[test]
#[ignore = "需要独立进程隔离其他测试的显存读数"]
fn alt_clone_cpu_frames() -> anyhow::Result<()> {
    let mut meter = crate::metrics::Meter::new()?;
    let mut cpu = Cpu::new();
    let mut app = App::new(crate::graph::parse(crate::SAMPLE)?, None, String::new());
    cpu.snapshot(&mut app, None)?;
    let original = app.doc.clone();
    let (offset, zoom) = app.camera();
    let start = egui::pos2(75., -15.) * zoom + offset;
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::ALT,
    };
    for i in 0..=61 {
        let p = start + vec2(2., 1.) * i.min(60) as f32;
        let mut events = vec![egui::Event::PointerMoved(p)];
        if i == 0 {
            events.insert(0, egui::Event::ModifiersChanged(egui::Modifiers::ALT));
            events.push(button(p, true));
        } else if i == 61 {
            events.push(button(p, false));
        }
        cpu.frame(
            &mut app,
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
                ..Default::default()
            },
            [1440, 900],
            None,
            None,
        );
        meter.sample()?;
        assert_eq!(app.doc["nodes"][0], original["nodes"][0]);
        assert_eq!(crate::graph::list(&app.doc["nodes"]).len(), 7);
        let [x, y] = crate::graph::pair(&app.doc["nodes"][6]["pos"]);
        assert!(((x - 5.) * zoom - (p.x - start.x)).abs() < 0.01);
        assert!(((y - 5.) * zoom - (p.y - start.y)).abs() < 0.01);
    }
    meter.report()?;
    Ok(())
}

/// 共用一个全屏网格的多个控件。局部插入导致后续顶点编号移动，
/// 右侧的离屏顶点则让整批网格跨过 4096 物理像素的精度切换点。
#[test]
fn retained_mesh_sequence_and_precision() {
    use egui::{Color32 as C, pos2};
    let mut c = Compare::new();
    c.incremental = true;
    let size = [1171, 847];
    let mut partial = 0;
    let mut rows = 0;
    for i in 0..72 {
        let phase = i % 12;
        c.frame(size, 1.25, i % 2, |ui| {
            let mut mesh = egui::Mesh::default();
            let mut cell = |x: f32, y: f32, color| {
                mesh.add_colored_rect(Rect::from_min_size(pos2(x, y), vec2(199.41, 17.27)), color);
            };
            // 顶部和底部控件同批绘制时，旧的整网格失效策略每次都覆盖全窗。
            cell(1., -6., C::BLACK);
            for row in 0..28 {
                let y = row as f32 * 24.03 + 0.34;
                cell(7., y, C::from_black_alpha(125));
                if row == 6 {
                    if phase != 3 {
                        cell(
                            10.,
                            y + 2.,
                            C::from_rgba_unmultiplied(31, 125, 197, (i * 3) as u8),
                        );
                    }
                    if phase == 5 {
                        cell(8., y + 5., C::YELLOW);
                        cell(202., y + 5., C::WHITE);
                    }
                }
                if row == 21 {
                    cell(203., y + (i % 4) as f32, C::LIGHT_BLUE);
                }
            }
            // 极远处的顶点不会出现在画面中，但影响其他三角形的子像素量化。
            if matches!(phase, 7 | 8) {
                cell(3500., 16., C::GOLD);
            }
            mesh.colored_vertex(pos2(340.42, 1.27), C::YELLOW);
            mesh.colored_vertex(pos2(360.93, 674.55), C::GREEN);
            mesh.colored_vertex(pos2(765.89, 341.03), C::RED);
            let k = mesh.vertices.len() as u32;
            mesh.add_triangle(k - 3, k - 2, k - 1);
            if phase == 10 {
                // 尾部变化与中间变化同时存在，不能直接复用旧尾部。
                mesh.add_colored_rect(Rect::from_min_size(pos2(9.51, 38.), vec2(21., 23.)), C::RED);
            }
            ui.painter().add(mesh);
        });
        if let Some(n) = c.drawn {
            rows += n;
            if matches!(phase, 7 | 9) {
                assert_eq!(n, size[1]);
            } else if matches!(phase, 1 | 2 | 8) {
                // 这几帧拓扑不变且两处改动之间有完整未动条带。
                // 增删控件时刷新范围还随 CPU 核数变化，不能规定固定的部分帧总数。
                assert!(n > 0 && n < size[1]);
            }
            partial += usize::from(n > 0 && n < size[1]);
        }
    }
    println!(
        "mesh_sequence_exact=72 partial={partial} rows={rows} total={}",
        72 * size[1]
    );
}

/// 同一纹理被多个控件引用，整图替换、局部上传、换 ID 和不可见纹理分别覆盖。
/// 用独立上游软件渲染器比较每个 RGBA 字节，任何一处残留都应报错。
#[test]
fn retained_thumbnail_stream() {
    use egui::{Color32 as C, ColorImage, TextureOptions, pos2};
    let mut c = Compare::new();
    c.incremental = true;
    let size = [1237, 885];
    let mut image = c.ctx.load_texture(
        "preview",
        ColorImage::filled([24, 24], C::RED),
        TextureOptions::LINEAR,
    );
    let mut unused = c.ctx.load_texture(
        "hidden",
        ColorImage::filled([16, 16], C::BLACK),
        TextureOptions::NEAREST,
    );
    let mut counts = [0usize; 3];
    for i in 0..48 {
        let color = C::from_rgba_unmultiplied(46, i * 5, 155, 194);
        match i % 4 {
            0 => image.set(ColorImage::filled([24, 24], color), TextureOptions::LINEAR),
            1 => image.set_partial(
                [8, 5],
                ColorImage::filled([7, 9], color),
                TextureOptions::LINEAR,
            ),
            2 => unused.set(ColorImage::filled([16, 16], color), TextureOptions::NEAREST),
            _ => {
                image = c.ctx.load_texture(
                    "preview",
                    ColorImage::filled([24, 24], color),
                    TextureOptions::LINEAR,
                )
            }
        }
        c.frame(size, 1.5, (i % 2) as usize, |ui| {
            let p = ui.painter();
            p.rect_filled(ui.max_rect(), 0, C::DARK_BLUE);
            for y in [24.2, 399.6] {
                let rect = Rect::from_min_size(pos2(28., y), vec2(125., 64.));
                p.image(
                    image.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    C::WHITE,
                );
                p.rect_filled(rect.shrink(11.), 7, C::from_black_alpha(70));
            }
        });
        if let Some(n) = c.drawn {
            counts[0] += usize::from(n == 0);
            counts[1] += usize::from(n > 0 && n < size[1]);
            counts[2] += n;
        }
    }
    println!(
        "thumbnail_exact=48 kept={} partial={} rows={} total={}",
        counts[0],
        counts[1],
        counts[2],
        48 * size[1]
    );
    if c.drawn.is_some() {
        assert_eq!(&counts[..2], &[12, 35]);
    }
}

/// 固定内置图，只注入解码事件。这里不调用 animate，不创建窗口或连接服务。
/// 用变化的二维色带暴露脏行遗漏、通道错序，以及同一纹理更新后误读旧帧的问题。
#[cfg(all(windows, feature = "metrics"))]
#[test]
fn inference_pixels_native_preview() -> Result<()> {
    use crate::{backend::Event, probe::inference::GRAPH};
    let mut app = App::new(crate::graph::parse(GRAPH)?, None, String::new());
    app.inference = Some(Default::default());
    let mut cpu = Cpu::new();
    let size = [2160, 1350];
    let mut window = vec![0; size[0] * size[1]];
    for step in 0..6 {
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            time: Some(step as f64 / 30.),
            ..Default::default()
        };
        raw.viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(1.5);
        if (1..=4).contains(&step) {
            let pixels = image::RgbImage::from_fn(256, 192, |x, y| {
                image::Rgb([x as u8, y as u8, (x / 3 + y / 3 + step * 20) as u8])
            });
            let image = egui::ColorImage::from_rgb([256, 192], pixels.as_raw());
            let event = if step < 4 {
                Event::Live("3".into(), image.into(), true)
            } else {
                let mut png = std::io::Cursor::new(Vec::new());
                pixels.write_to(&mut png, image::ImageFormat::Png)?;
                let original = crate::gallery::Original::store(png.get_ref(), [256, 192])?;
                Event::Output("5".into(), image.into(), original, false)
            };
            // 直接注入时绕过队列的任务归属检查，手动复现 run_event 的观察顺序。
            app.inference.as_mut().unwrap().observe(&event);
            app.event(&cpu.ctx, event);
        }
        cpu.preserved = step > 0;
        cpu.frame(&mut app, raw, size, Some(&mut window), None);
        let run = app.inference.as_mut().unwrap();
        run.presented(std::time::Instant::now())?;
        assert_eq!(
            run.checked_images(),
            (step.min(3) as usize, usize::from(step >= 4))
        );
    }
    Ok(())
}

/// 双层子图采样时，相机会持续缩放和平移。使用周期性二维色带覆盖非整数坐标，
/// 最后同时绘制采样图和成图，覆盖网格拆分及来源标签。
#[cfg(all(windows, feature = "metrics"))]
#[test]
fn inference_pixels_nested_camera() -> Result<()> {
    use crate::{
        backend::Event,
        probe::inference::{Inference, pack_sample},
    };
    let doc = crate::graph::parse(include_str!("../../scripts/compat/checkpoint.json"))?;
    let mut app = App::new(pack_sample(&doc, true)?, None, String::new());
    let mut run = Inference::nested_fixture();
    let mut cpu = Cpu::new();
    let size = [2160, 1350];
    let mut window = vec![0; size[0] * size[1]];
    let mut failures = Vec::new();
    for step in 0..=36 {
        let t = step as f32 * 0.33;
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            time: Some(t.into()),
            ..Default::default()
        };
        raw.viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(1.5);
        // 只驱动相机，测量对象在 animate 之后装入，不触发网络提交。
        app.animate(t);
        app.inference = Some(run);
        if step > 0 {
            let edge = if step == 36 { 1024 } else { 512 };
            let pixels = image::RgbImage::from_fn(edge, edge, |x, y| {
                image::Rgb([(x + step) as u8, y as u8, (x / 3 + y / 3 + step * 20) as u8])
            });
            let image = egui::ColorImage::from_rgb([edge as usize; 2], pixels.as_raw());
            let event = if step < 36 {
                Event::Live("11:12:3".into(), image.into(), true)
            } else {
                let mut png = std::io::Cursor::new(Vec::new());
                pixels.write_to(&mut png, image::ImageFormat::Png)?;
                let original = crate::gallery::Original::store(png.get_ref(), [1024; 2])?;
                Event::Output("11:5".into(), image.into(), original, false)
            };
            app.inference.as_mut().unwrap().observe(&event);
            app.event(&cpu.ctx, event);
        }
        cpu.preserved = step > 0;
        cpu.frame(&mut app, raw, size, Some(&mut window), None);
        run = app.inference.take().unwrap();
        if let Err(e) = run.presented(std::time::Instant::now()) {
            failures.push(format!("step={step} {e:#}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{}/36 {:?}",
        failures.len(),
        &failures[..failures.len().min(5)]
    );
    assert_eq!(run.checked_images(), (35, 1));
    Ok(())
}

/// 实际执行事件走 Gallery::live、布局和窗口颜色打包。每帧变色确保在比较
/// 两个窗口的同时也检查最新像素真的显示在节点中，防止两个窗口都没有预览。
#[test]
fn retained_live_preview_updates() -> Result<()> {
    use crate::backend::Event;
    use egui::{Color32, ColorImage};
    let doc = crate::graph::parse(include_str!("../../examples/gradient.json"))?;
    let (mut a, mut b) = (
        App::new(doc.clone(), None, String::new()),
        App::new(doc.clone(), None, String::new()),
    );
    let (mut full, mut live) = (Cpu::new(), Cpu::new());
    let size = [2160, 1350];
    let mut expected = vec![0; size[0] * size[1]];
    let mut dst = expected.clone();
    let mut counts = [0usize; 2];
    let mut costs = [vec![], vec![]];
    #[cfg(all(windows, feature = "metrics"))]
    let mut meter = std::env::var_os("BETTER_CUI_METER_LIVE_PREVIEW")
        .map(|_| crate::metrics::Meter::new())
        .transpose()?;
    for i in 0..64 {
        let rgb = [24 + i as u8 * 3, 201, 101];
        let image = ColorImage::filled(
            if (21..41).contains(&i) {
                [128, 192]
            } else {
                [224, 128]
            },
            Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
        );
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            time: Some(i as f64 / 30.),
            ..Default::default()
        };
        raw.viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(1.5);
        for k in [i % 2, 1 - i % 2] {
            let (cpu, app, buffer) = if k == 0 {
                (&mut full, &mut a, &mut expected)
            } else {
                (&mut live, &mut b, &mut dst)
            };
            cpu.preserved = k != 0 && i > 0;
            app.event(
                &cpu.ctx,
                Event::Live("6".into(), image.clone().into(), true),
            );
            let start = Instant::now();
            cpu.frame(app, raw.clone(), size, Some(buffer), None);
            if i >= 4 {
                costs[k].push(start.elapsed().as_micros());
            }
        }
        #[cfg(all(windows, feature = "metrics"))]
        if let Some(m) = &mut meter {
            m.sample()?;
        }
        assert!(expected == dst, "预览残影，帧 {i}");
        let word = u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]);
        if i >= 4 {
            assert!(
                dst.iter().filter(|&&v| v == word).count() > 500,
                "预览未更新，帧 {i}"
            );
            counts[0] += usize::from(live.refreshed > 0 && live.refreshed < size[1]);
            counts[1] += live.refreshed;
        }
    }
    #[cfg(all(windows, feature = "metrics"))]
    if let Some(m) = meter {
        m.report()?;
    }
    let [full_us, live_us] = costs.map(|mut v| {
        v.sort_unstable();
        v[v.len() / 2]
    });
    println!(
        "preview_exact=64 pixels={} measured=60 partial={} rows={} total={} full_us={} incremental_us={}",
        64 * size[0] * size[1],
        counts[0],
        counts[1],
        60 * size[1],
        full_us,
        live_us
    );
    if live.previous.is_some() {
        assert!(counts[0] >= 50);
    }
    assert!(a.doc == doc && b.doc == doc);
    Ok(())
}

/// 即使本帧图像可见，绘制后释放了该纹理就不能保留对应的网格。
/// 下一帧再次引用旧编号时应按已缺失处理。
#[test]
fn retained_texture_freed_after_paint() {
    use egui::{Color32 as C, ColorImage, TextureOptions, pos2};
    let mut c = Compare::new();
    c.incremental = true;
    let mut handle = Some(c.ctx.load_texture(
        "one frame",
        ColorImage::filled([16, 16], C::RED),
        TextureOptions::LINEAR,
    ));
    let id = handle.as_ref().unwrap().id();
    for i in 0..4 {
        c.frame([944, 651], 1., i % 2, |ui| {
            ui.painter().image(
                id,
                Rect::from_min_size(pos2(12., 56.), vec2(160., 80.)),
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                C::WHITE,
            );
            if i == 1 {
                drop(handle.take());
            }
        });
        if i == 1 {
            assert!(c.previous.is_none());
        }
        if i == 2
            && let Some(rows) = c.drawn
        {
            assert_eq!(rows, 651);
        }
    }
}

/// 既核对平移缩放，也沿用上一帧像素检查节点移动、复位和静止。二者
/// 使用同一份 egui 图元；曲线本身的近似误差另由解析采样测试独立检查。
#[test]
fn long_crossings_full_and_retained() -> Result<()> {
    let doc = crate::probe::long_crossings(1000)?;
    let mut c = Compare::new();
    c.incremental = true;
    let mut app = App::new(doc, None, String::new());
    for (i, t) in [0., 0.1, 0.7, 1.1, 1.7, 2.3, 3.2, 3.7]
        .into_iter()
        .enumerate()
    {
        app.animate(t);
        c.frame([1373, 955], 1.5, i % 2, |ui| app.ui(ui));
    }
    anyhow::ensure!(c.cached_frames == 0, "合成图意外进入大网格分块");
    let mut c = Compare::new();
    c.incremental = true;
    let mut before = None;
    let mut moved = None;
    for (i, delta) in [0., 0., 120., 120., 0., 0.].into_iter().enumerate() {
        c.frame([1121, 765], 1.5, i % 2, |ui| {
            use egui::{Color32 as C, pos2};
            let area = ui.max_rect();
            let p = ui.painter_at(area);
            p.rect_filled(area, 0, C::from_rgb(30, 32, 40));
            crate::canvas::curve(
                &p,
                pos2(-17000., -500.),
                pos2(17750., 1000. + delta),
                C::from_rgb(105, 185, 235),
                2.,
            );
            crate::canvas::curve(
                &p,
                pos2(15000., 90. + delta),
                pos2(-14000., 90. + delta),
                C::WHITE,
                2.,
            );
            p.rect_filled(
                Rect::from_min_size(pos2(340., 60. + delta), vec2(70., 60.)),
                4.,
                C::from_rgb(118, 91, 150),
            );
        });
        if i == 1 {
            before = Some(c.rhs.clone());
        }
        if i == 3 {
            moved = Some(c.rhs.clone());
        }
    }
    assert!(before != moved && before.as_ref() == Some(&c.rhs));
    assert_eq!(c.cached_frames, 0);
    println!(
        "long_crossings registry_rgba=match motion_frames=8 endpoint_frames=6 tiles=0 restored=match"
    );
    Ok(())
}

/// 使用两个独立上下文分别生成矢量线和扫描线，避免两个光栅器共享同一张
/// 预烘焙连线图而掩盖坐标偏移。对比对象限于连线有贡献的像素，排除纯色背景。
#[test]
fn dense_links_against_vector() -> Result<()> {
    if !crate::canvas::dense::available() {
        return Ok(());
    }
    let doc = crate::probe::long_crossings(1000)?;
    let mut before = App::new(doc.clone(), None, String::new());
    let mut after = App::new(doc, None, String::new());
    let mut vector = Compare::new();
    let mut direct = Compare::new();
    direct.incremental = true;
    vector
        .ctx
        .data_mut(|d| d.insert_temp(egui::Id::unique("reference_links"), true));
    let mut count = 0;
    let mut active = 0;
    // 与原生窗口一致。仅变更 DPI 而保持小画幅，无法覆盖真实 200% 缩放的连线层。
    for ctx in [&vector.ctx, &direct.ctx] {
        ctx.input_mut(|i| i.max_texture_side = 4096);
    }
    let small = [1., 1.25, 1.5, 2., 2.5].map(|dpi| ([1441, 905], dpi));
    for (size, dpi) in small.into_iter().chain([([2880, 1800], 2.)]) {
        let mut previous = None;
        for (i, t) in [0., 0.7, 1.7, 1.7].into_iter().enumerate() {
            before.animate(t);
            after.animate(t);
            vector.frame(size, dpi, i % 2, |ui| before.ui(ui));
            direct.frame(size, dpi, i % 2, |ui| after.ui(ui));
            let id = crate::canvas::dense::layer_id(&direct.ctx).expect("必须实际覆盖扫描线");
            if let Some(old) = previous.replace(id) {
                assert_eq!(old, id, "相同尺寸应沿用软件纹理编号");
            }
            let (mut n, mut sum, mut lost, mut extra) = (0usize, 0usize, 0usize, 0usize);
            for (a, b) in vector.lhs.iter().zip(&direct.rhs) {
                let blue = |p: &[u8; 4]| p[2].saturating_sub(p[0]);
                if blue(a).max(blue(b)) > 30 {
                    n += 1;
                    sum += a[2].abs_diff(b[2]) as usize;
                    lost += usize::from(blue(a) > 65 && blue(b) < 20);
                    extra += usize::from(blue(b) > 65 && blue(a) < 20);
                }
            }
            assert!(n > 20000);
            let mean = sum as f64 / n as f64;
            println!(
                "dense_check size={size:?} dpi={dpi} t={t} pixels={n} blue_error={mean:.3} lost={lost} extra={extra}"
            );
            // 模拟 DPI 会改变抗锯齿权重。逐帧限制平均偏差，并单独约束明显错位。
            assert!(mean < 1. && (lost + extra) * 10000 < n);
            count += 1;
            active += n;
        }
    }
    println!("dense_links vector_frames={count} color_samples={active}");
    crate::canvas::links::Style::parse("hidden")?.set(&direct.ctx);
    direct.frame([1441, 905], 1.5, 0, |ui| after.ui(ui));
    assert!(crate::canvas::dense::layer_id(&direct.ctx).is_none());
    // 恢复显示时使用新图。再切到稀疏画布，确保该纹理不随窗口一直驻留。
    crate::canvas::links::Style::default().set(&direct.ctx);
    direct.frame([1441, 905], 1.5, 0, |ui| after.ui(ui));
    assert!(crate::canvas::dense::layer_id(&direct.ctx).is_some());
    let mut sparse = App::new(crate::probe::stress(1000, false)?, None, String::new());
    direct.frame([1441, 905], 1.5, 0, |ui| sparse.ui(ui));
    assert!(crate::canvas::dense::layer_id(&direct.ctx).is_none());
    println!("dense_links texture_reused=true hidden_release=true sparse_release=true");
    Ok(())
}

/// 小地图上的连线保持静止，真实相机一直在运动。旧路径逐条绘制，
/// 新路径重用透明底图，选区和视口边框必须仍在相同位置。
#[test]
fn dense_links_minimap() -> Result<()> {
    let doc = crate::probe::long_crossings(320)?;
    let mut old = App::new(doc.clone(), None, String::new());
    let mut new = App::new(doc, None, String::new());
    old.minimap.visible = true;
    new.minimap.visible = true;
    let mut a = Compare::new();
    let mut b = Compare::new();
    b.incremental = true;
    a.ctx
        .data_mut(|d| d.insert_temp(egui::Id::unique("reference_map"), true));
    let mut sampled = 0;
    for dpi in [1., 1.25, 1.5, 2.] {
        let mut previous = None;
        for i in 0..4 {
            old.animate(i as f32 * 0.52);
            new.animate(i as f32 * 0.52);
            let size = [1437, 903];
            a.frame(size, dpi, i % 2, |ui| old.ui(ui));
            b.frame(size, dpi, i % 2, |ui| new.ui(ui));
            assert!(old.minimap.layer_id().is_none());
            if i == 0 {
                assert!(new.minimap.layer_id().is_none());
                continue;
            }
            let id = new.minimap.layer_id().expect("静止的地图几何应复用纹理");
            if let Some(last) = previous.replace(id) {
                assert_eq!(id, last);
            }
            let panel = new.minimap.last_panel.unwrap();
            let mut pixels = 0;
            let mut totals = 0;
            let mut peak = 0;
            let mut large = 0;
            for (j, (x, y)) in a.lhs.iter().zip(&b.rhs).enumerate() {
                let pos = egui::pos2((j % size[0]) as f32, (j / size[0]) as f32) / dpi;
                if !panel.expand(1.).contains(pos) {
                    assert_eq!(x, y);
                    continue;
                }
                let error = x.iter().zip(y).map(|(m, n)| m.abs_diff(*n)).max().unwrap() as usize;
                totals += error;
                peak = peak.max(error);
                large += usize::from(error > 12);
                pixels += 1;
            }
            let mean = totals as f64 / pixels as f64;
            println!(
                "minimap_compare dpi={dpi} frame={i} mean={mean:.4} peak={peak} above_12={large} samples={pixels}"
            );
            assert!(mean < 1. && large * 1000 < pixels);
            sampled += pixels;
        }
    }
    new.minimap.visible = false;
    b.frame([1437, 903], 1.5, 0, |ui| new.ui(ui));
    assert!(new.minimap.layer_id().is_none());
    println!("dense_links minimap_samples={sampled} minimap_release=true");
    Ok(())
}
