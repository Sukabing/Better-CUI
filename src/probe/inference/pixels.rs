//! 显式推理测量的独立像素校验。窗口线程只保留源图引用和可见区域的像素副本。
//! 严格核对所需的串行参考光栅及逐像素比较由后台完成，普通窗口不创建线程。
use anyhow::{Context, Result, ensure};
use egui::{
    ClippedPrimitive, Color32, ColorImage, Pos2, Rect, TextureId, TextureOptions, TexturesDelta,
    epaint::{ImageDelta, Mesh, Primitive},
};
use raster_reference as old;
use std::{
    sync::{
        Arc,
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Check {
    // 同一个 UI 帧收到多张图时只检查最终进入网格的那一张。
    source: Option<Arc<ColorImage>>,
    area: Option<(Rect, Rect)>,
    pending: Option<Result<Snapshot>>,
    pub(super) badge: Option<Rect>,
}

impl Check {
    pub(super) fn received(&mut self, image: &Arc<ColorImage>) {
        self.source = Some(Arc::clone(image));
        self.area = None;
    }

    pub(super) fn visible(&mut self, area: Option<(Rect, Rect)>) {
        // 旧矩形不能沿用。父节点在首张成图到达时会重新划分网格。
        self.area = area;
    }

    pub(super) fn inspect(&mut self, dpi: f32, width: usize, buffer: &[[u8; 4]]) {
        let Some((target, clip)) = self.area.take() else {
            return;
        };
        if let Some(image) = self.source.take() {
            self.pending = Some(Snapshot::capture(
                image, target, clip, dpi, width, buffer, self.badge,
            ));
        }
    }

    /// 只有 present 和 DXGI 采样均成功，才可把此帧交给后台并计入结果。
    pub(super) fn presented(&mut self, worker: &mut Worker, kind: Kind) -> Result<()> {
        if let Some(snapshot) = self.pending.take() {
            worker.submit(kind, snapshot?)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Kind {
    Live,
    Final,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Stats {
    pub(super) frames: usize,
    pub(super) pixels: usize,
    pub(super) excluded: usize,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Report {
    pub(super) live: Stats,
    pub(super) result: Stats,
    copy: Duration,
    compare: Duration,
    copy_max: Duration,
    compare_max: Duration,
}

enum Command {
    Compare(Kind, Snapshot),
    // 与快照共享先进先出顺序。只在汇总和测试断言时等待，绝不跳过最后一帧。
    Flush(SyncSender<Result<Report>>),
    Stop,
}

#[derive(Default)]
pub(super) struct Worker {
    background: Option<(SyncSender<Command>, JoinHandle<()>)>,
    submit: Duration,
    submit_max: Duration,
}

impl Worker {
    /// 两路图片共用一个线程。最多一项正在串行绘制、一项排队；满时反压，
    /// 不丢帧。完整的参考窗口缓冲只存在于正在进行的那次比较中。
    fn submit(&mut self, kind: Kind, snapshot: Snapshot) -> Result<()> {
        let start = Instant::now();
        if self.background.is_none() {
            let (tx, rx) = mpsc::sync_channel(1);
            let handle = thread::Builder::new()
                .name("preview-verifier".into())
                .spawn(move || {
                    let mut report = Report::default();
                    let mut errors = Vec::new();
                    while let Ok(command) = rx.recv() {
                        match command {
                            Command::Stop => break,
                            Command::Flush(reply) => {
                                let _ = reply.send(if errors.is_empty() {
                                    Ok(report)
                                } else {
                                    Err(anyhow::anyhow!("{}", errors.join(" · ")))
                                });
                            }
                            Command::Compare(kind, snapshot) => {
                                let start = Instant::now();
                                report.copy += snapshot.copy;
                                report.copy_max = report.copy_max.max(snapshot.copy);
                                match snapshot.compare() {
                                    Ok((count, excluded)) => {
                                        let stats = match kind {
                                            Kind::Live => &mut report.live,
                                            Kind::Final => &mut report.result,
                                        };
                                        stats.excluded += excluded;
                                        stats.frames += 1;
                                        stats.pixels += count;
                                    }
                                    Err(error) => errors.push(format!("{kind:?} {error:#}")),
                                }
                                let elapsed = start.elapsed();
                                report.compare += elapsed;
                                report.compare_max = report.compare_max.max(elapsed);
                            }
                        }
                    }
                })?;
            self.background = Some((tx, handle));
        }
        let (tx, _) = self.background.as_ref().unwrap();
        tx.send(Command::Compare(kind, snapshot))
            .map_err(|_| anyhow::anyhow!("像素校验线程已退出"))?;
        // 此处记录首次启动、排队及背压，和采集快照的耗时分开统计。
        let elapsed = start.elapsed();
        self.submit += elapsed;
        self.submit_max = self.submit_max.max(elapsed);
        Ok(())
    }

    pub(super) fn flush(&self) -> Result<Report> {
        let Some((tx, _)) = &self.background else {
            return Ok(Report::default());
        };
        let (reply, result) = mpsc::sync_channel(0);
        tx.send(Command::Flush(reply))
            .map_err(|_| anyhow::anyhow!("无法汇总像素校验结果"))?;
        result.recv().context("像素校验线程未返回结果")?
    }

    pub(super) fn timings(&self, report: &Report) {
        let ms = |d: Duration| d.as_secs_f64() * 1000.;
        println!(
            "preview_audit frames={} copy_total_ms={:.3} copy_max_ms={:.3} enqueue_total_ms={:.3} enqueue_max_ms={:.3} worker_total_ms={:.3} worker_max_ms={:.3}",
            report.live.frames + report.result.frames,
            ms(report.copy),
            ms(report.copy_max),
            ms(self.submit),
            ms(self.submit_max),
            ms(report.compare),
            ms(report.compare_max)
        );
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // 窗口提前关闭或校验报错时也要收回后台线程和源图引用。
        if let Some((tx, handle)) = self.background.take() {
            let _ = tx.send(Command::Stop);
            let _ = handle.join();
        }
    }
}

/// 用独立发布的串行光栅器只画这一张图。重新创建纹理和完整 UV，不复制待测网格，
/// 避免错误的纹理增量或 UV 同时污染两边。保留物理原点，平移到局部缓冲区会改变
/// 三角形边界与重心坐标的浮点舍入，高对比度图像会因此出现人工色差。
fn reference(
    image: Arc<ColorImage>,
    target: Rect,
    clip: Rect,
    dpi: f32,
    width: usize,
    height: usize,
) -> Vec<[u8; 4]> {
    let id = TextureId::Managed(1);
    let mut mesh = Mesh::with_texture(id);
    mesh.add_rect_with_uv(
        target,
        Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
        Color32::WHITE,
    );
    let job = ClippedPrimitive {
        clip_rect: clip,
        primitive: Primitive::Mesh(mesh),
    };
    let mut textures = TexturesDelta::default();
    textures
        .set
        .entry(id)
        .or_default()
        .push(ImageDelta::full(image, TextureOptions::LINEAR));
    let mut rgba = vec![[0; 4]; width * height];
    old::EguiSoftwareRender::new(old::ColorFieldOrder::Rgba)
        .with_caching(false)
        .render(
            &mut old::BufferMutRef::new(&mut rgba, width, height),
            &[job],
            &textures,
            dpi,
        );
    rgba
}

/// 紧凑存储待测像素。参考光栅保持绝对坐标与实际窗口尺寸，不能平移顶点。
struct Snapshot {
    image: Arc<ColorImage>,
    target: Rect,
    clip: Rect,
    dpi: f32,
    width: usize,
    height: usize,
    badge: Option<Rect>,
    origin: [usize; 2],
    stride: usize,
    actual: Vec<[u8; 4]>,
    copy: Duration,
}

impl Snapshot {
    fn capture(
        image: Arc<ColorImage>,
        target: Rect,
        clip: Rect,
        dpi: f32,
        width: usize,
        buffer: &[[u8; 4]],
        badge: Option<Rect>,
    ) -> Result<Self> {
        let start = Instant::now();
        let [w, h] = image.resolution();
        ensure!(
            width > 0
                && buffer.len().is_multiple_of(width)
                && w > 0
                && h > 0
                && dpi.is_finite()
                && dpi > 0.,
            "无效的预览或窗口尺寸"
        );
        let height = buffer.len() / width;
        let area = (target * dpi).intersect(clip * dpi);
        ensure!(
            target.is_finite() && target.is_positive() && area.is_positive(),
            "预览网格不可见"
        );
        // 留出一圈物理像素避开边缘的抗锯齿，只取裁剪后完整落入窗口的像素。
        let x0 = (area.left().ceil() as usize).saturating_add(1);
        let y0 = (area.top().ceil() as usize).saturating_add(1);
        let x1 = width.min(area.right().floor() as usize).saturating_sub(1);
        let y1 = height.min(area.bottom().floor() as usize).saturating_sub(1);
        ensure!(
            x1.saturating_sub(x0) >= 16 && y1.saturating_sub(y0) >= 16,
            "可见预览区域不足 16×16"
        );
        let stride = x1 - x0;
        let mut actual = Vec::with_capacity(stride * (y1 - y0));
        for y in y0..y1 {
            actual.extend_from_slice(&buffer[y * width + x0..y * width + x1]);
        }
        Ok(Self {
            image,
            target,
            clip,
            dpi,
            width,
            height,
            badge,
            origin: [x0, y0],
            stride,
            actual,
            copy: start.elapsed(),
        })
    }

    fn compare(self) -> Result<(usize, usize)> {
        let Self {
            image,
            target,
            clip,
            dpi,
            width,
            height,
            badge,
            origin: [x0, y0],
            stride,
            actual,
            ..
        } = self;
        let [w, h] = image.resolution();
        let area = (target * dpi).intersect(clip * dpi);
        let expected = reference(image, target, clip, dpi, width, height);
        // 只扣除本帧实际绘制的标签及一圈物理抗锯齿像素，避免整幅图被遮挡仍通过。
        let badge = badge.map(|b| (b * dpi).expand(1.));
        let mut excluded = 0;
        for (dy, row) in actual.chunks_exact(stride).enumerate() {
            let y = y0 + dy;
            for (dx, &pixel) in row.iter().enumerate() {
                let x = x0 + dx;
                if badge.is_some_and(|b| b.contains(egui::pos2(x as f32 + 0.5, y as f32 + 0.5))) {
                    excluded += 1;
                    continue;
                }
                let i = y * width + x;
                let [_, r, g, b] = u32::from_ne_bytes(pixel).to_be_bytes();
                let [red, green, blue, alpha] = expected[i];
                ensure!(
                    alpha == 255 && [r, g, b] == [red, green, blue],
                    "窗口预览像素不符 ({x},{y}) 期望 {:?} 实际 {:?} 区域 {area:?} 源 {w}×{h}",
                    expected[i],
                    [r, g, b]
                );
            }
        }
        let total = actual.len();
        ensure!(
            total - excluded >= 256 && excluded <= total / 4,
            "来源标签遮挡过多"
        );
        Ok((total - excluded, excluded))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Color32, Pos2, vec2};

    #[test]
    fn inference_pixels_interpolation_and_stale_frame() -> Result<()> {
        // 2×2 的四角渐变，在 2× DPI 下变成 32×32。闭式计算颜色，
        // 不复用实际采样函数生成期望值。裁剪外刻意使用错误颜色。
        let source = Arc::new(ColorImage::new(
            [2, 2],
            vec![
                Color32::BLACK,
                Color32::RED,
                Color32::GREEN,
                Color32::YELLOW,
            ],
        ));
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(16., 16.));
        let clip = rect.shrink(2.);
        let mut buffer = vec![[0; 4]; 32 * 32];
        for y in 4..28 {
            for x in 4..28 {
                let channel =
                    |i: usize| ((i as f64 - 7.5) / 16. * 255.).clamp(0., 255.).round() as u8;
                buffer[y * 32 + x] =
                    u32::from_be_bytes([0, channel(x), channel(y), 0]).to_ne_bytes();
            }
        }
        let mut check = Check::default();
        check.received(&source);
        check.visible(Some((rect, clip)));
        check.inspect(2., 32, &buffer);
        let mut worker = Worker::default();
        assert_eq!(worker.flush()?.live.frames, 0);
        check.presented(&mut worker, Kind::Live)?;
        let live = worker.flush()?.live;
        assert_eq!((live.frames, live.pixels), (1, 484));
        let compare = |source, rect, clip, dpi, width, buffer: &[[u8; 4]], badge| {
            Snapshot::capture(source, rect, clip, dpi, width, buffer, badge)?.compare()
        };
        // 模拟相同纹理 ID 的一张新图只刷新了部分行。
        buffer[15 * 32 + 12] = [0; 4];
        assert!(compare(source.clone(), rect, clip, 2., 32, &buffer, None).is_err());
        assert!(compare(source.clone(), rect, rect.shrink(6.), 2., 32, &buffer, None).is_err());
        let small = Rect::from_center_size(egui::pos2(6.25, 7.75), vec2(1., 1.));
        let (checked, excluded) =
            compare(source.clone(), rect, clip, 2., 32, &buffer, Some(small))?;
        assert!(excluded > 0 && checked + excluded == 484);
        assert!(compare(source, rect, clip, 2., 32, &buffer, Some(clip)).is_err());
        Ok(())
    }

    #[test]
    fn worker_limits_backlog_and_keeps_every_presented_snapshot() -> Result<()> {
        let source = Arc::new(ColorImage::filled([2, 2], Color32::WHITE));
        let rect = Rect::from_min_size(egui::pos2(11., 17.), vec2(18., 18.));
        let mut buffer = vec![u32::from_be_bytes([0, 255, 255, 255]).to_ne_bytes(); 64 * 48];
        let mut worker = Worker::default();
        let mut check = Check::default();
        for _ in 0..12 {
            check.received(&source);
            check.visible(Some((rect, rect)));
            check.inspect(1., 64, &buffer);
            let snapshot = check.pending.as_ref().unwrap().as_ref().unwrap();
            assert!(Arc::ptr_eq(&source, &snapshot.image));
            assert_eq!(snapshot.actual.len(), 16 * 16);
            assert_eq!(snapshot.origin, [12, 18]);
            check.presented(&mut worker, Kind::Live)?;
        }
        // softbuffer 随时可能被下一帧覆盖，已经提交的快照不能再引用它。
        buffer.fill([0; 4]);
        let live = worker.flush()?.live;
        assert_eq!((live.frames, live.pixels), (12, 12 * 256));
        // 最后一帧错误必须由屏障返回，不能只在下一次提交时发现。
        check.received(&source);
        check.visible(Some((rect, rect)));
        check.inspect(1., 64, &buffer);
        assert_eq!(worker.flush()?.result.frames, 0);
        check.presented(&mut worker, Kind::Final)?;
        assert!(
            worker
                .flush()
                .err()
                .unwrap()
                .to_string()
                .contains("窗口预览像素不符")
        );
        assert!(worker.flush().is_err());
        Ok(())
    }
}
