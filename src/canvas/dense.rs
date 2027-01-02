//! 缩略视图的密集长线。每条边先求像素覆盖率，再按文档顺序混色。
//! 只处理普通端口之间的细线。控件、节点、分线点仍由相同的 egui 图层叠放。
use super::*;
use egui::{ColorImage, TextureHandle, TextureOptions};
use rayon_core::{ThreadPool, ThreadPoolBuilder};
use std::sync::{Arc, OnceLock};

// 每像素 4 字节，描绘缓冲与合成器副本合计至多 40 MiB。包含右、下各一个保护像素。
const MAX_LAYER_PIXELS: usize = 5 * 1024 * 1024;

#[derive(PartialEq)]
struct Line {
    points: Vec<Pos2>,
    color: C,
}

#[derive(PartialEq)]
struct Scene {
    lines: Vec<Line>,
    width: f32,
    size: [usize; 2],
}

/// 同一窗口最多持有一张连线图。比较实际坐标和颜色，避免撤销、跨标签页或
/// 调色时误用旧图。无须把这个临时图层写入工作流或保存在每个标签的 Canvas 上。
#[derive(Clone)]
struct Layer {
    scene: Arc<Scene>,
    pass: u64,
    texture: TextureHandle,
    image: Arc<ColorImage>,
}

fn pool() -> Option<&'static ThreadPool> {
    static WORKERS: OnceLock<Option<ThreadPool>> = OnceLock::new();
    WORKERS
        .get_or_init(|| {
            let n = std::thread::available_parallelism().ok()?.get().min(6);
            if n < 2 {
                return None;
            }
            ThreadPoolBuilder::new()
                .num_threads(n)
                .thread_name(|i| format!("cpu-links-{i}"))
                .build()
                .ok()
        })
        .as_ref()
}

/// 同一条线的相邻小段共用端点。抗锯齿边界取最大覆盖率，每个像素只混色一次，
/// 避免在细分点上累积出亮斑。暂存数组只清理本条线实际访问过的位置。
struct Coverage {
    alpha: Vec<u8>,
    touched: Vec<usize>,
    stride: usize,
    first: usize,
    end: usize,
}

/// 预乘的 RGBA 在透明层内按 source-over 混合。输入线色不透明，
/// 使用同一覆盖率插值四个字节，避免先缩放再混合导致的双重舍入。
#[inline]
fn blend(dst: &mut C, color: C, alpha: u8) {
    if alpha == 255 {
        *dst = color;
        return;
    }
    let [r, g, b, _] = color.to_array();
    let old = dst.to_array();
    let mix = |c: u8, d: u8| {
        ((c as u16 * alpha as u16 + d as u16 * (255 - alpha as u16) + 127) / 255) as u8
    };
    *dst = C::from_rgba_premultiplied(
        mix(r, old[0]),
        mix(g, old[1]),
        mix(b, old[2]),
        mix(255, old[3]),
    );
}

impl Coverage {
    /// 在较长的轴上逐行前进，沿较短的轴只检查笔宽涉及的几个像素。
    /// 像素中心在 n + 0.5。投影在端点之外时使用到端点的距离以闭合接缝。
    #[inline]
    fn segment<const STEEP: bool>(
        &mut self,
        a: Pos2,
        b: Pos2,
        radius: f32,
        direct: Option<C>,
        dst: &mut [C],
    ) {
        let axes = |p: Pos2| if STEEP { (p.y, p.x) } else { (p.x, p.y) };
        let (mut u, mut v) = axes(a);
        let (mut x, mut y) = axes(b);
        if x < u {
            std::mem::swap(&mut u, &mut x);
            std::mem::swap(&mut v, &mut y);
        }
        let (lo, hi, left, right) = if STEEP {
            (self.first, self.end, 0, self.stride)
        } else {
            (0, self.stride, self.first, self.end)
        };
        let du = x - u;
        let dv = y - v;
        if du <= 0. {
            return;
        }
        let slope = dv / du;
        let scale = (1. + slope * slope).sqrt();
        let inv = 1. / scale;
        let span = radius * scale;
        let start = lo.max((u - radius + 0.5) as usize);
        let stop = hi.min((x + radius + 0.5) as usize);
        for i in start..stop {
            let p = i as f32 + 0.5;
            let center = v + (p - u) * slope;
            let first = left.max((center - span + 0.5) as usize);
            let end = right.min((center + span + 0.5) as usize);
            let middle = p > u + radius && p < x - radius;
            // 纵坐标单调时，其余线段的覆盖范围不会越过端点上下各一个半径。
            // 中间行无需记录覆盖率再回读；折返、浅斜段和接缝仍走最大值路径。
            if STEEP
                && middle
                && let Some(color) = direct
            {
                let base = (i - self.first) * self.stride;
                for j in first..end {
                    let d = (j as f32 + 0.5 - center).abs() * inv;
                    blend(&mut dst[base + j], color, ((radius - d) * 255. + 0.5) as u8);
                }
                continue;
            }
            for j in first..end {
                let q = j as f32 + 0.5;
                let d = if !middle && p - u + (q - v) * slope < 0. {
                    ((p - u) * (p - u) + (q - v) * (q - v)).sqrt()
                } else if !middle && p - x + (q - y) * slope > 0. {
                    ((p - x) * (p - x) + (q - y) * (q - y)).sqrt()
                } else {
                    (q - center).abs() * inv
                };
                let a = ((radius - d) * 255. + 0.5) as u8;
                if a == 0 {
                    continue;
                }
                let offset = if STEEP {
                    (i - self.first) * self.stride + j
                } else {
                    (j - self.first) * self.stride + i
                };
                let old = &mut self.alpha[offset];
                if *old == 0 {
                    self.touched.push(offset)
                }
                *old = (*old).max(a);
            }
        }
    }
    fn paint(&mut self, lines: &[Line], radius: f32, dst: &mut [C]) {
        for line in lines {
            let increasing = line.points.windows(2).all(|p| p[0].y <= p[1].y);
            let monotone = increasing || line.points.windows(2).all(|p| p[0].y >= p[1].y);
            for pair in line.points.windows(2) {
                let [a, b] = [pair[0], pair[1]];
                if a.y.max(b.y) + radius < self.first as f32
                    || a.y.min(b.y) - radius >= self.end as f32
                {
                    continue;
                }
                if (a.y - b.y).abs() > (a.x - b.x).abs() {
                    self.segment::<true>(a, b, radius, monotone.then_some(line.color), dst);
                } else {
                    self.segment::<false>(a, b, radius, None, dst);
                }
            }
            for i in self.touched.drain(..) {
                blend(&mut dst[i], line.color, std::mem::take(&mut self.alpha[i]));
            }
        }
    }
}

impl Scene {
    fn image(&self, pool: &ThreadPool) -> ColorImage {
        let mut image = ColorImage::filled(self.size, C::TRANSPARENT);
        self.redraw(pool, &mut image);
        image
    }

    /// 各条带先擦净自己的旧像素。沿用上一帧的物理页，避免平移过程中
    /// 每帧分配并在主线程初始化数百万像素。
    fn redraw(&self, pool: &ThreadPool, image: &mut ColorImage) {
        let [w, h] = self.size;
        let rows = h.div_ceil(2 * pool.current_num_threads()).max(48);
        pool.scope(|scope| {
            for (i, dst) in image.pixels_mut().chunks_mut(w * rows).enumerate() {
                scope.spawn(move |_| {
                    dst.fill(C::TRANSPARENT);
                    Coverage {
                        alpha: vec![0; dst.len()],
                        touched: vec![],
                        stride: w,
                        first: i * rows,
                        end: i * rows + dst.len() / w,
                    }
                    .paint(&self.lines, 0.5 * (self.width + 1.), dst);
                });
            }
        });
    }
}

/// 尺寸为物理像素。预算和设备边长限制都要包含 blit 需要的保护像素。
fn layer_size(size: Vec2, limit: usize) -> Option<[usize; 2]> {
    if !size.is_finite() || size.max_elem() > 4095. || size.min_elem() < 2. {
        return None;
    }
    let [w, h] = [size.x as usize + 1, size.y as usize + 1];
    (w <= limit && h <= limit && w * h <= MAX_LAYER_PIXELS).then_some([w, h])
}

/// 必须满足负载、图层和内存上限才切换到扫描线。采样在整像素上对齐，
/// 额外一行一列使软件合成器可以直接复制着色行，无须逐点双线性过滤。
fn prepare(
    p: &Painter,
    canvas: &Canvas,
    segments: &[crate::route_view::Segment],
) -> Option<(Scene, Rect)> {
    #[cfg(test)]
    if p.ctx().data(|d| {
        d.get_temp::<bool>(egui::Id::unique("reference_links"))
            .unwrap_or(false)
    }) {
        return None;
    }
    let dpi = p.pixels_per_point();
    if segments.len() < 256
        || canvas.zoom * 3. > 1.
        || !(1.0..=2.5).contains(&dpi)
        || canvas.wires.is_some()
        // 弹窗未关闭时旧线的一部分也可能暂时隐藏，不能复用包含整条边的图层。
        || canvas.pending_link.is_some()
        || matches!(canvas.drag, Some(Drag::Wire(..)))
        || !p.is_visible()
    {
        return None;
    }
    let view = p.clip_rect();
    let origin = (view.min.to_vec2() * dpi).floor();
    let size = (view.max.to_vec2() * dpi).ceil() - origin;
    let [w, h] = layer_size(size, p.ctx().input(|i| i.max_texture_side))?;
    let mut length = 0.;
    for seg in segments {
        if seg.handles.is_some() || seg.color.a() != 255 {
            return None;
        }
        let (a, b) = (canvas.screen(seg.a), canvas.screen(seg.b));
        if !a.is_finite() || !b.is_finite() {
            return None;
        }
        // 横向已离开屏幕时，不能把数千条不可见的长线计入收益估算。
        let ext = crate::route_view::port_offset(a, b).x + 1.;
        if !ext.is_finite() {
            return None;
        }
        if a.x.max(b.x) + ext < view.left() || a.x.min(b.x) - ext > view.right() {
            continue;
        }
        length += (a.y.max(b.y).min(view.max.y) - a.y.min(b.y).max(view.min.y)).max(0.) * dpi;
    }
    if length < (w * h) as f32 * 0.09 {
        return None;
    }
    let mut lines = Vec::with_capacity(segments.len());
    for seg in segments {
        let (a, b) = (canvas.screen(seg.a), canvas.screen(seg.b));
        let d = crate::route_view::port_offset(a, b);
        if !Rect::from_two_pos(a, b)
            .expand2(d + Vec2::splat(1.))
            .intersects(view)
        {
            continue;
        }
        let mut push = |mut points: Vec<Pos2>| {
            for p in &mut points {
                *p = *p * dpi - origin;
            }
            lines.push(Line {
                points,
                color: seg.color,
            });
        };
        if (a.y - b.y).abs() < 0.01 {
            let (l, r) = horizontal_span(a.x, b.x, d.x);
            push(vec![pos2(l, a.y), pos2(r, a.y)]);
        } else if a.distance(b) < 250. {
            push(seg.spline(a, b, canvas.zoom, 1.).flatten(Some(0.4 / dpi)));
        } else {
            spline::trace(
                [a, a + d, b - d, b],
                view.expand(2. + 4. / dpi),
                0.38 / dpi,
                push,
            );
        }
    }
    let rect = Rect::from_min_size((origin / dpi).to_pos2(), size / dpi);
    Some((
        Scene {
            lines,
            width: dpi,
            size: [w, h],
        },
        rect,
    ))
}

pub(super) fn paint(p: &Painter, canvas: &Canvas, segments: &[crate::route_view::Segment]) -> bool {
    let id = egui::Id::unique("dense_links");
    let Some((scene, rect)) = prepare(p, canvas, segments) else {
        p.ctx().data_mut(|d| d.remove::<Option<Layer>>(id));
        return false;
    };
    let Some(pool) = pool() else { return false };
    let size = scene.size;
    // 先从窗口上下文取出，再下发任务。后台或纹理增量仍持有旧图时不可原地写。
    let old = p
        .ctx()
        .data_mut(|d| d.remove_temp::<Option<Layer>>(id))
        .flatten();
    // 同一帧若还要画第二个画布，上一层的纹理编号可能仍在提交队列中。
    let layer = if let Some(mut layer) = old
        && layer.scene.size == scene.size
        && layer.pass != p.ctx().cumulative_pass_nr()
    {
        if *layer.scene != scene {
            if let Some(image) = Arc::get_mut(&mut layer.image) {
                scene.redraw(pool, image);
            } else {
                layer.image = Arc::new(scene.image(pool));
            }
            // 固定尺寸更新已有软件纹理，避免让合成器每帧重新申请整张底图。
            layer
                .texture
                .set_partial([0, 0], layer.image.clone(), TextureOptions::NEAREST);
            layer.scene = Arc::new(scene);
        }
        layer.pass = p.ctx().cumulative_pass_nr();
        layer
    } else {
        let image = Arc::new(scene.image(pool));
        let texture = p
            .ctx()
            .load_texture("dense_links", image.clone(), TextureOptions::NEAREST);
        Layer {
            pass: p.ctx().cumulative_pass_nr(),
            scene: Arc::new(scene),
            texture,
            image,
        }
    };
    let texture = layer.texture.id();
    p.ctx().data_mut(|d| d.insert_temp(id, Some(layer)));
    blit(p, texture, rect, size);
    true
}

/// 将右边及底部各留一个保护像素的 CPU 图层放回原来的物理位置。
pub(super) fn blit(p: &Painter, texture: egui::TextureId, rect: Rect, [w, h]: [usize; 2]) {
    let uv = Rect::from_min_max(Pos2::ZERO, pos2(1. - 1. / w as f32, 1. - 1. / h as f32));
    // 当前软件后端需要在两枚矩形三角形之后还能向前读一个索引才走整行路径。
    // 追加零面积三角形，不改变包围盒和任何像素。否则会改走按三角形插值的
    // 双线性路径，跨大三角形插值的累积误差可能使连线相对节点偏移。
    let mut mesh = egui::Mesh::with_texture(texture);
    mesh.add_rect_with_uv(rect, uv, C::WHITE);
    mesh.add_triangle(0, 0, 0);
    p.add(mesh);
}

#[cfg(test)]
pub(crate) fn available() -> bool {
    pool().is_some()
}

#[cfg(test)]
pub(crate) fn layer_id(ctx: &egui::Context) -> Option<egui::TextureId> {
    ctx.data(|d| {
        d.get_temp::<Option<Layer>>(egui::Id::unique("dense_links"))
            .flatten()
            .map(|layer| layer.texture.id())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_links_hidpi_budget_includes_guard_pixels() {
        let view = vec2(2880., 1640.);
        assert_eq!(layer_size(view, 4096), Some([2881, 1641]));
        assert_eq!(layer_size(view, 2048), None);
        assert_eq!(layer_size(vec2(2559., 2047.), 4096), Some([2560, 2048]));
        assert_eq!(layer_size(vec2(2560., 2047.), 4096), None);
        assert_eq!(layer_size(vec2(4095., 100.), 4096), Some([4096, 101]));
        assert_eq!(layer_size(vec2(4096., 100.), 8192), None);
        assert_eq!(layer_size(vec2(0., 10.), 4096), None);
        assert_eq!(layer_size(vec2(f32::NAN, 10.), 4096), None);
    }

    /// 独立的逐像素投影慢路径，不使用扫描线斜率、端点分区和条带索引。
    /// 极短段、跨屏、接近水平及垂直的折返、行边界和半像素偏移都需要覆盖。
    #[test]
    fn dense_links_scan_matches_distance() {
        let Some(pool) = pool() else { return };
        let mut samples = 0;
        let mut peak = 0;
        for width in [1., 1.25, 1.5, 2., 2.5] {
            let points = vec![
                pos2(-95., -14.),
                pos2(78.12, 35.03),
                pos2(78., 350.2),
                pos2(95., 85.),
                pos2(3.3, 85.04),
                pos2(6.82, 94.91),
                pos2(6.87, 94.92),
                pos2(146., -90.),
                pos2(48.5, 116.5),
                pos2(-9., 222.6),
                pos2(5.7, 83.2),
                pos2(122., 41.1),
            ];
            // 首轮包含折返，第二轮纵坐标单调。后者会在连接处以外直接混色。
            let mut sorted = points.clone();
            sorted.sort_by(|a, b| a.y.total_cmp(&b.y));
            for points in [points, sorted] {
                let scene = Scene {
                    lines: vec![Line {
                        points,
                        color: C::WHITE,
                    }],
                    width,
                    size: [102, 247],
                };
                let image = scene.image(pool);
                for (i, pixel) in image.pixels().iter().enumerate() {
                    let p = pos2((i % 102) as f32 + 0.5, (i / 102) as f32 + 0.5);
                    let d = scene.lines[0]
                        .points
                        .windows(2)
                        .map(|pair| {
                            let diff = pair[1] - pair[0];
                            p.distance(
                                pair[0]
                                    + diff
                                        * ((p - pair[0]).dot(diff) / diff.length_sq())
                                            .clamp(0., 1.),
                            )
                        })
                        .fold(f32::INFINITY, f32::min);
                    let expected = ((0.5 * (1. + width) - d) * 255. + 0.5) as u8;
                    peak = peak.max(pixel.a().abs_diff(expected));
                    assert_eq!(pixel.to_array(), [pixel.a(); 4]);
                    samples += 1;
                }
            }
        }
        assert!(peak <= 1, "{peak}");
        println!("dense_links distance_samples={samples} max_alpha_error={peak}");
    }

    /// 同一条线回头时不能二次叠色。不同连线相交时，后画的那条必须覆盖前面。
    #[test]
    fn dense_links_alpha_order() {
        let Some(pool) = pool() else { return };
        let a = pos2(-100., 31.);
        let b = pos2(90., 31.);
        let mut scene = Scene {
            width: 1.,
            size: [64, 65],
            lines: vec![
                Line {
                    points: vec![a, b, a],
                    color: C::RED,
                },
                Line {
                    points: vec![pos2(21., -2.), pos2(21., 80.)],
                    color: C::BLUE,
                },
            ],
        };
        let img = scene.image(pool);
        assert_eq!(img[(33, 30)].to_array(), [128, 0, 0, 128]);
        assert_eq!(img[(21, 30)].to_array(), [64, 0, 128, 192]);
        scene.lines.reverse();
        assert_eq!(scene.image(pool)[(21, 30)].to_array(), [128, 0, 64, 192]);
    }
}
