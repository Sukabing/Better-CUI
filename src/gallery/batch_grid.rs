//! 节点内部的批量输出预览。单元格、图像像素和翻页按钮都使用画布坐标，
//! 因此节点缩放时点击区域与绘制同步。状态只附在本批首帧，不写进工作流。
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridHit {
    Open(usize),
    Select(usize),
    Back,
    Next,
    Previous,
}

impl GridHit {
    pub(crate) fn image(self) -> Option<usize> {
        match self {
            Self::Open(i) | Self::Select(i) => Some(i),
            _ => None,
        }
    }
}

/// 原版使用原件大小，不能根据缩略图的取整结果判断相同宽高比。
/// 仅在最终转换成 egui 的屏幕坐标时降到 f32，避免等面积的两种排法选错列数。
#[derive(Clone, Copy)]
struct Grid {
    origin: Pos2,
    cell: Vec2,
    cols: usize,
    mixed: bool,
    zoom: f32,
}

impl Grid {
    fn new(
        area: Rect,
        zoom: f32,
        sizes: impl ExactSizeIterator<Item = [usize; 2]>,
    ) -> Option<Self> {
        let mut sizes = sizes;
        let count = sizes.len();
        let [w, h] = sizes.next()?;
        if w == 0 || h == 0 || !area.is_positive() || !area.is_finite() || zoom <= 0. {
            return None;
        }
        let mut extent = w.max(h);
        let mut mixed = false;
        for [x, y] in sizes {
            if x == 0 || y == 0 {
                return None;
            }
            mixed |= (x as u128) * (h as u128) != (y as u128) * (w as u128);
            extent = extent.max(x).max(y);
        }
        let (w, h) = if mixed {
            (extent as f64, extent as f64)
        } else {
            (w as f64, h as f64)
        };
        let width = f64::from(area.width()) / f64::from(zoom);
        let height = f64::from(area.height()) / f64::from(zoom);
        let mut best = 0.;
        let mut cols = 1;
        // 所有格子等大，最大化占用面积等价于最大化缩放倍数。
        // 宽度约束只会越来越紧。一旦受宽度限制，后续列数都不可能更优。
        for n in 1..=count {
            let sx = width / n as f64 / w;
            let sy = height / count.div_ceil(n) as f64 / h;
            let scale = sx.min(sy).min(1.);
            if scale > best {
                best = scale;
                cols = n;
            }
            if sx <= sy || best == 1. {
                break;
            }
        }
        let cell = vec2((w * best) as f32, (h * best) as f32) * zoom;
        let origin = area.min + vec2((area.width() - cell.x * cols as f32) * 0.5, 0.);
        Some(Self {
            origin,
            cell,
            cols,
            mixed,
            zoom,
        })
    }

    fn bounds(&self, i: usize) -> Rect {
        let xy = vec2((i % self.cols) as f32, (i / self.cols) as f32);
        Rect::from_min_size(self.origin + xy * self.cell, self.cell)
    }

    /// 混排时命中完整方格。极端纵横比或极小预览要限制留白，避免产生负尺寸。
    fn image(&self, cell: Rect, [w, h]: [usize; 2]) -> Rect {
        if !self.mixed {
            return cell;
        }
        let img = fit(cell, vec2(w as f32, h as f32));
        img.shrink((2. * self.zoom).min(img.width().min(img.height()) * 0.25))
    }
}

/// 与原版 Canvas 的图片控件共用 15 个逻辑单位的底边。网格也要留出这段空间，
/// 否则选中或取消单张预览时，底部按钮和相邻格子的命中区域会错位。
fn image_area(mut area: Rect, zoom: f32, show: bool) -> (Rect, bool) {
    let reserve = 15. * zoom;
    // 极小的子图单元仍需有可点击的图片，不能用标题吃掉整个单元。
    let caption = show && area.height() > reserve;
    if caption {
        area.max.y -= reserve;
    }
    (area, caption)
}

/// 单张和选中一张使用同一套约束。原件的尺寸未经过缩略图取整，
/// 对小图也只允许放大到一个原始像素对应一个画布单位。
fn single(area: Rect, [w, h]: [usize; 2], zoom: f32) -> Rect {
    let size = vec2(w as f32, h as f32);
    let scale = (area.width() / size.x)
        .min(area.height() / size.y)
        .min(zoom);
    Rect::from_center_size(area.center(), size * scale)
}

fn size_label(dst: Rect, [w, h]: [usize; 2], z: f32) -> (String, Pos2) {
    (
        format!("{w} × {h}"),
        dst.center_bottom() + vec2(0., 10. * z),
    )
}

impl Gallery {
    /// 与设置页共用同一份窗口状态，持久化只写入本地偏好文件。
    pub(crate) fn show_sizes(ctx: &Context) -> bool {
        ctx.data(|d| {
            d.get_temp(egui::Id::unique("Comfy.Node.AllowImageSizeDraw"))
                .unwrap_or(true)
        })
    }

    pub(crate) fn set_sizes(ctx: &Context, show: bool) {
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique("Comfy.Node.AllowImageSizeDraw"), show));
        ctx.request_repaint();
    }

    pub(crate) fn size_menu(ui: &mut Ui) {
        let mut show = Self::show_sizes(ui.ctx());
        if ui.checkbox(&mut show, "在预览下方显示图片尺寸").changed() {
            Self::set_sizes(ui.ctx(), show);
        }
    }

    pub(crate) fn focused(&self, id: &str) -> Option<usize> {
        let frames = self.nodes.get(id)?;
        frames
            .first()?
            .focused
            .filter(|&i| frames.len() > 1 && i < frames.len())
    }

    /// 控制按钮不携带图像下标。图片批次可能在交互之间被替换，始终重新检查长度。
    pub(crate) fn grid_action(&mut self, id: &str, hit: GridHit) {
        if let GridHit::Open(i) = hit {
            self.open(id, i);
            return;
        }
        let Some(batch) = self.nodes.get_mut(id) else {
            return;
        };
        let n = batch.len();
        if n < 2 {
            return;
        }
        let index = &mut batch[0].focused;
        *index = match hit {
            GridHit::Select(i) if i < n => Some(i),
            GridHit::Back => None,
            GridHit::Next => index.map(|i| (i + 1) % n),
            GridHit::Previous => index.map(|i| (i + n - 1) % n),
            _ => return,
        };
    }

    /// 同一个绘制入口服务节点和子图外露的预览。大批次也显示全部缩略图，
    /// 仅访问与视口相交的像素，不调取原件、不分配新的纹理。
    pub fn grid(
        &self,
        id: &str,
        p: &Painter,
        area: Rect,
        pointer: Pos2,
        z: f32,
    ) -> Option<GridHit> {
        let frames = self.nodes.get(id)?;
        let n = frames.len();
        if !area.is_positive() || n == 0 || z <= 0. {
            return None;
        }
        let clip = p.clip_rect().intersect(area);
        if !clip.is_positive() {
            return None;
        }
        let p = &p.with_clip_rect(clip);
        let pointer = if clip.contains(pointer) {
            pointer
        } else {
            Pos2::new(-1e6, -1e6)
        };
        // 音频波形和视频封面仍使用各自的时长标记，避免把封面尺寸当作视频尺寸。
        let media = |frame: &Frame| frame.original.as_ref().is_some_and(|o| o.media.is_some());
        let (area, caption) = image_area(area, z, !media(&frames[0]) && Self::show_sizes(p.ctx()));
        if n == 1 || self.focused(id).is_some() {
            let i = self.focused(id).unwrap_or(0);
            let frame = &frames[i];
            let dst = if n == 1 && media(frame) {
                fit(area, frame.thumb.resolution_vec2())
            } else {
                single(area, frame.size(), z)
            };
            let hot = dst.contains(pointer);
            self.paint_frame(p, frame, dst);
            if caption && !media(frame) && z >= 0.35 {
                let (text, baseline) = size_label(dst, frame.size(), z);
                // 原版给的是文字基线，egui 的锚点则对齐字框。
                let galley =
                    p.layout_no_wrap(text, egui::FontId::proportional(10. * z), C::from_gray(188));
                if let Some(row) = galley.rows.first() {
                    let offset = row.glyphs.first().map_or(0., |glyph| glyph.pos.y);
                    let origin = baseline - vec2(galley.size().x * 0.5, offset);
                    p.galley(origin, galley, C::from_gray(188));
                }
            }
            if n > 1
                && let Some(hit) = buttons(p, area, z, i, n, pointer)
            {
                return Some(hit);
            }
            if hot {
                outline(p, dst);
            }
            return hot.then_some(GridHit::Open(i));
        }
        let grid = Grid::new(area, z, frames.iter().map(Frame::size))?;
        let mut hovered = None;
        for (i, frame) in frames.iter().enumerate() {
            let cell = grid.bounds(i);
            if !cell.intersects(clip) {
                continue;
            }
            let dst = grid.image(cell, frame.size());
            self.paint_frame(p, frame, dst);
            if grid.mixed && cell.width() > 6. * z {
                p.rect_stroke(
                    cell.shrink(2. * z),
                    0,
                    (z, C::from_gray(143)),
                    egui::StrokeKind::Inside,
                );
            }
            if hovered.is_none() && cell.contains(pointer) {
                hovered = Some(GridHit::Select(i));
                outline(p, cell);
            }
        }
        hovered
    }

    fn paint_frame(&self, p: &Painter, frame: &Frame, dst: Rect) {
        let preview = self
            .hover
            .as_ref()
            .filter(|h| frame.original.as_ref().is_some_and(|o| h.player.matches(o)))
            .and_then(|h| h.texture.as_ref())
            .unwrap_or(&frame.thumb);
        paint(p, preview, dst);
        if let Some(info) = frame.original.as_ref().and_then(|o| o.media)
            && dst.width() > 74.
            && dst.height() > 34.
        {
            let label = if info.video { "视频" } else { "音频" };
            let badge = Rect::from_min_size(dst.left_bottom() + vec2(5., -26.), vec2(66., 21.));
            p.rect_filled(badge, 4, C::from_black_alpha(205));
            p.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                format!("{label} {:.1}s", info.preview_seconds()),
                egui::FontId::proportional(11.),
                C::WHITE,
            );
        }
    }
}

fn outline(p: &Painter, dst: Rect) {
    p.rect_stroke(dst, 2, (1.5, BLUE), egui::StrokeKind::Inside);
}

/// 常规尺寸沿用原版右侧两个 30×30 按钮。窄小的子图分格里缩小按钮，
/// 保证下一张和返回网格的命中区分离。多位页码在空间足够时向左展开。
fn buttons(p: &Painter, r: Rect, z: f32, i: usize, n: usize, pointer: Pos2) -> Option<GridHit> {
    let unit = z.min(r.height() / 90.).min(r.width() / 60.);
    let side = 30. * unit;
    let right = r.right() - 10. * unit;
    let page = format!("{}/{n}", i + 1);
    let width = (page.len() as f32 * 7. + 6.).clamp(30., r.width() / unit - 20.) * unit;
    let mut hit = None;
    for (label, action, y, w) in [
        ("×", GridHit::Back, r.top() + 10. * unit, side),
        (page.as_str(), GridHit::Next, r.bottom() - 40. * unit, width),
    ] {
        let rect = Rect::from_min_size(pos2(right - w, y), vec2(w, side));
        let hot = rect.contains(pointer);
        if hot {
            hit = Some(action);
        }
        p.rect_filled(
            rect,
            4. * unit,
            if hot {
                C::from_gray(238)
            } else {
                C::from_gray(51)
            },
        );
        if side > 6. {
            p.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(12. * unit),
                if hot { C::BLACK } else { C::WHITE },
            );
        }
    }
    hit
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Context as _, Result};
    use serde_json::Value;

    #[test]
    fn batch_grid_sizes_and_tiny_cells() {
        let ctx = Context::default();
        assert!(Gallery::show_sizes(&ctx));
        ctx.data_mut(|data| {
            data.insert_temp(egui::Id::unique("Comfy.Node.AllowImageSizeDraw"), false)
        });
        assert!(!Gallery::show_sizes(&ctx));
        assert!(Gallery::show_sizes(&Context::default()));
        let tiny = Rect::from_min_size(pos2(4., 9.), vec2(20., 12.));
        assert_eq!(image_area(tiny, 1., true), (tiny, false));
        let area = Rect::from_min_size(pos2(0., 0.), vec2(550., 460.));
        let (reserved, show) = image_area(area, 2., true);
        assert!(show);
        assert_eq!(reserved.height(), 430.);
        let dst = single(reserved, [32, 18], 2.);
        assert_eq!(dst.size(), vec2(64., 36.));
        assert_eq!(
            size_label(dst, [32, 18], 2.),
            ("32 × 18".into(), pos2(275., 253.))
        );
        assert_eq!(image_area(area, 2., false), (area, false));
    }

    #[test]
    fn batch_grid_lifetime() {
        let mut g = Gallery::default();
        let ctx = Context::default();
        let frame = egui::ColorImage::filled([12, 8], C::WHITE);
        let id = "2:8";
        g.nodes.insert(id.into(), vec![]);
        assert_eq!(g.focused(id), None);
        for j in 0..37 {
            g.insert(&ctx, id.into(), frame.clone(), None, j > 0);
        }
        g.grid_action(id, GridHit::Select(36));
        g.grid_action(id, GridHit::Next);
        assert_eq!(g.focused(id), Some(0));
        g.grid_action(id, GridHit::Previous);
        g.begin_branch(&["2:9".into()].into_iter().collect());
        assert_eq!(g.focused(id), Some(36));
        g.insert(&ctx, id.into(), frame.clone(), None, false);
        g.insert(&ctx, id.into(), frame, None, true);
        assert_eq!(g.focused(id), None);
        g.grid_action(id, GridHit::Select(1));
        g.clear_media();
        assert_eq!(g.focused(id), None);
        assert!(Grid::new(Rect::EVERYTHING, 1., std::iter::empty()).is_none());
    }

    /// 不把原版计算函数翻写进断言。浏览器从真实控件读出 imageRects，并记录
    /// drawImage 的目标坐标。每一格分别比较命中边界、像素范围和控件选择序列。
    #[test]
    #[ignore = "由 scripts/compat/batch_grid.py 生成原版测量数据"]
    fn batch_grid_original() -> Result<()> {
        let Some(path) = std::env::var_os("BETTER_CUI_BATCH_RECTS") else {
            return Ok(());
        };
        let cases: Vec<Value> = serde_json::from_slice(&std::fs::read(path)?)?;
        let ctx = Context::default();
        let mut total = 0;
        let (mut labels, mut selected, mut actions) = (0, 0, 0);
        assert_eq!(cases.len(), 20);
        for c in cases {
            let sizes: Vec<[usize; 2]> = serde_json::from_value(c["sizes"].clone())?;
            let n = sizes.len();
            let mut g = Gallery::default();
            for (i, &size) in sizes.iter().enumerate() {
                g.insert(
                    &ctx,
                    "6".into(),
                    egui::ColorImage::filled(size, C::WHITE),
                    None,
                    i > 0,
                );
            }
            for zoom in [0.35, 1., 1.75] {
                let start = pos2(11., 52.);
                let area = Rect::from_min_size(
                    start,
                    vec2(
                        c["width"].as_f64().unwrap() as f32,
                        c["height"].as_f64().unwrap() as f32,
                    ) * zoom,
                );
                let (area, caption) = image_area(area, zoom, c["show"].as_bool().unwrap());
                let dst = single(area, sizes[n - 1], zoom);
                let [x, y, w, h]: [f32; 4] = serde_json::from_value(c["selected"].clone())?;
                let reference = Rect::from_min_size(start + vec2(x, y) * zoom, vec2(w, h) * zoom);
                assert!(
                    dst.min.distance(reference.min) < 0.001
                        && dst.max.distance(reference.max) < 0.001
                );
                selected += 1;
                if caption {
                    let (text, x, y): (String, f32, f32) =
                        serde_json::from_value(c["label"].clone())?;
                    let (label, baseline) = size_label(dst, sizes[n - 1], zoom);
                    assert_eq!(label, text);
                    assert!(baseline.distance(start + vec2(x, y) * zoom) < 0.001);
                    labels += 1;
                } else {
                    assert!(c["label"].is_null());
                }
                if n == 1 {
                    continue;
                }
                let grid = Grid::new(area, zoom, sizes.iter().copied()).context("网格尺寸无效")?;
                for (i, &size) in sizes.iter().enumerate() {
                    let cell = grid.bounds(i);
                    for (key, rect) in [("rects", cell), ("draws", grid.image(cell, size))] {
                        let [x, y, w, h]: [f32; 4] = serde_json::from_value(c[key][i].clone())?;
                        let expected =
                            Rect::from_min_size(start + vec2(x, y) * zoom, vec2(w, h) * zoom);
                        assert!(
                            rect.min.distance(expected.min) < 0.001
                                && rect.max.distance(expected.max) < 0.001,
                            "n={n} i={i} z={zoom} {key} {rect:?} != {expected:?}"
                        );
                    }
                    total += 1;
                }
            }
            if n == 1 {
                continue;
            }
            use GridHit::*;
            for (j, action) in [
                Select(n - 1),
                Next,
                Previous,
                Next,
                Back,
                Select(n - 1),
                Back,
            ]
            .into_iter()
            .enumerate()
            {
                actions += 1;
                g.grid_action("6", action);
                assert_eq!(serde_json::json!(g.focused("6")), c["path"][j]);
            }
        }
        assert_eq!((total, selected, labels, actions), (540, 60, 30, 98));
        println!(
            "batch_grid_reference cases=20 zooms=3 cells={total} images={selected} labels={labels} actions={actions}"
        );
        Ok(())
    }
}
