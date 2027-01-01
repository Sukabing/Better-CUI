//! 当前图的 CPU 小地图。工作流坐标随 Geometry 失效，视口、选区和执行状态
//! 每帧直接读取。密集连线稳定后仅在窗口内保留一张小尺寸透明位图。
use super::*;

const SIZE: Vec2 = vec2(250., 200.);
const EDGE: C = C::from_rgb(77, 84, 98);
const PANEL: C = C::from_rgb(29, 32, 39);

pub(super) struct Plan {
    nodes: Vec<Rect>,
    links: Vec<[Pos2; 2]>,
    groups: Vec<(Rect, C)>,
    center: Pos2,
    scale: f32,
}

impl Plan {
    fn new(g: &V, layout: &Geometry) -> Self {
        let mut ids = HashMap::new();
        let mut extent = Rect::NOTHING;
        let mut nodes = Vec::with_capacity(layout.rects.len());
        for (i, n) in list(&g["nodes"]).iter().enumerate() {
            // 原版以 pos 及 renderingSize 计算，不计标题、分线点、子图边界和组。
            // 高度仍取 Rust 实际布局，包含媒体预览扩展和异常高度保护。
            let mut rect = layout.rects[i];
            if !collapsed(n) {
                rect.min.y = pair(&n["pos"])[1];
            }
            if rect.is_finite() && rect.is_positive() {
                extent = extent.union(rect);
                ids.insert(key(&n["id"]), i);
            } else {
                rect = Rect::NOTHING;
            }
            nodes.push(rect);
        }
        let (center, size) = if extent.is_positive() && extent.size().is_finite() {
            (extent.center(), extent.size().max(vec2(2500., 2000.)))
        } else {
            (pos2(50., 50.), Vec2::splat(100.))
        };
        let scale = (SIZE.x / size.x).min(SIZE.y / size.y) * 0.9;
        // 旧数组、新对象格式共用端点解析；缺失端点不能落到第一个节点。
        let links = list(&g["links"])
            .iter()
            .filter_map(|link| {
                let a = nodes[*ids.get(&key(slot(link, 1)))?];
                let b = nodes[*ids.get(&key(slot(link, 3)))?];
                Some([
                    a.right_top() + vec2(0., a.height() * 0.2),
                    b.left_top() + vec2(0., b.height() * 0.2),
                ])
            })
            .collect();
        let groups = list(&g["groups"])
            .iter()
            .filter_map(|group| {
                let b = &group["bounding"];
                let rect =
                    Rect::from_min_size(pos2(num(&b[0]), num(&b[1])), vec2(num(&b[2]), num(&b[3])));
                (rect.is_positive() && rect.is_finite())
                    .then(|| (rect, color(text(&group["color"]), C::from_rgb(51, 51, 85))))
            })
            .collect();
        Self {
            nodes,
            links,
            groups,
            center,
            scale,
        }
    }

    fn world(&self, panel: Rect, at: Pos2) -> Pos2 {
        self.center + (at - panel.center()) / self.scale
    }
}

/// 用投影后的端点作为键。拖动节点或更换图时，连续两次投影相同才创建位图，
/// 避免在移动期间反复重建。选择、运行状态和相机都不影响小地图的连线。
#[derive(Default)]
struct Edges {
    points: Vec<[Pos2; 2]>,
    panel: Option<Rect>,
    dpi: f32,
    layer: Option<egui::TextureHandle>,
}

impl Edges {
    fn draw(p: &Painter, points: &[[Pos2; 2]], offset: Vec2) {
        for ends in points {
            let ends = ends.map(|v| v - offset);
            p.line_segment(ends, (0.6, DIM));
            for end in ends {
                p.circle_filled(end, 0.8, DIM);
            }
        }
    }

    fn paint(&mut self, p: &Painter, panel: Rect, plan: &Plan) {
        let dpi = p.pixels_per_point();
        let point = |v: Pos2| panel.center() + (v - plan.center) * plan.scale;
        let origin = (panel.min.to_vec2() * dpi).floor();
        let extent = (panel.max.to_vec2() * dpi).ceil() - origin;
        let size = [extent.x as usize + 1, extent.y as usize + 1];
        let cache = plan.links.len() >= 128
            && (0.75..=3.).contains(&dpi)
            && size.iter().copied().max().unwrap() <= p.ctx().input(|i| i.max_texture_side);
        #[cfg(test)]
        let cache = cache
            && !p.ctx().data(|d| {
                d.get_temp::<bool>(egui::Id::unique("reference_map"))
                    .unwrap_or(false)
            });
        if !cache {
            *self = Self::default();
            for &e in &plan.links {
                Self::draw(p, &[e.map(point)], Vec2::ZERO);
            }
            return;
        }
        if self.panel != Some(panel)
            || self.dpi != dpi
            || self.points.len() != plan.links.len()
            || !self
                .points
                .iter()
                .zip(&plan.links)
                .all(|(prev, e)| *prev == e.map(point))
        {
            self.layer = None;
            self.panel = Some(panel);
            self.dpi = dpi;
            self.points.clear();
            self.points.extend(plan.links.iter().map(|e| e.map(point)));
            Self::draw(p, &self.points, Vec2::ZERO);
            return;
        }
        let rect = Rect::from_min_size((origin / dpi).to_pos2(), extent / dpi);
        let texture = self.layer.get_or_insert_with(|| {
            // 仍用 egui 的 0.6 点笔划和圆点光栅化。单独的上下文不消费主窗口字形
            // 或纹理增量；平移整数物理像素，保留不同 DPI 下边缘的采样相位。
            let [w, h] = size;
            let ctx = egui::Context::default();
            let mut raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    vec2(w as f32, h as f32) / dpi,
                )),
                ..Default::default()
            };
            raw.viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(dpi);
            let mut out = ctx.run_ui(raw, |ui| {
                Self::draw(ui.painter(), &self.points, origin / dpi)
            });
            let jobs = ctx.tessellate(std::mem::take(&mut out.shapes), dpi);
            use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
            let mut pixels = vec![[0u8; 4]; w * h];
            EguiSoftwareRender::new(ColorFieldOrder::Rgba)
                .with_caching(false)
                .render(
                    &mut BufferMutRef::new(&mut pixels, w, h),
                    &jobs,
                    &out.textures_delta,
                    dpi,
                );
            out.textures_delta.clear();
            let image =
                egui::ColorImage::from_rgba_premultiplied(size, bytemuck::cast_slice(&pixels));
            p.ctx()
                .load_texture("minimap_links", image, egui::TextureOptions::NEAREST)
        });
        super::dense::blit(p, texture.id(), rect, size);
    }
}

/// 选项属于当前窗口，切换文档不重置，也不写入用户的 ComfyUI 设置。
pub(crate) struct Minimap {
    pub visible: bool,
    #[cfg(test)]
    pub last_panel: Option<Rect>,
    #[cfg(test)]
    pub link_toggle: Option<Rect>,
    options: bool,
    pub(crate) colors: bool,
    pub(crate) links: bool,
    pub(crate) groups: bool,
    pub(crate) bypass: bool,
    pub(crate) errors: bool,
    wheel: bool,
    edges: Edges,
}

impl Default for Minimap {
    fn default() -> Self {
        Self {
            visible: false,
            #[cfg(test)]
            last_panel: None,
            #[cfg(test)]
            link_toggle: None,
            options: false,
            colors: false,
            links: true,
            groups: true,
            bypass: true,
            errors: true,
            wheel: false,
            edges: Edges::default(),
        }
    }
}

impl Minimap {
    #[cfg(test)]
    pub fn layer_id(&self) -> Option<egui::TextureId> {
        self.edges.layer.as_ref().map(egui::TextureHandle::id)
    }

    #[cfg(test)]
    pub fn shows_links(&self) -> bool {
        self.links
    }

    pub fn panel(&self, r: Rect) -> Option<Rect> {
        // 窄画布给侧栏和节点留出操作空间，恢复窗口宽度后自动恢复小地图。
        (self.visible && r.width() >= 420. && r.height() >= 300.)
            .then(|| Rect::from_min_size(r.max - SIZE - vec2(14., 14.), SIZE))
    }

    fn options_rect(&self, viewport: Rect, panel: Rect) -> Option<Rect> {
        // 不够并排时覆盖地图主体，保留设置和关闭按钮。
        let left = if panel.left() - viewport.left() >= 180. {
            panel.left() - 174.
        } else {
            panel.left() + 6.
        };
        self.options
            .then(|| Rect::from_min_size(pos2(left, panel.top() + 28.), vec2(168., 168.)))
    }

    /// 模型拖放与滚动都要避开选项面板，包括面板内未分配给控件的空白。
    pub fn covers(&self, viewport: Rect, pos: Pos2) -> bool {
        self.panel(viewport).is_some_and(|r| {
            r.contains(pos)
                || self
                    .options_rect(viewport, r)
                    .is_some_and(|o| o.contains(pos))
        })
    }

    /// egui 会把一个滚轮刻度平摊给后续帧。小地图按原始事件缩放一次，
    /// 指针移回主图后也不能把这次滚动的余量再用于主图或便签。
    pub fn consume_scroll(&mut self, ui: &Ui, viewport: Rect) {
        ui.input_mut(|i| {
            if i.events
                .iter()
                .any(|e| matches!(e, egui::Event::MouseWheel { .. }))
            {
                self.wheel = i
                    .pointer
                    .hover_pos()
                    .is_some_and(|p| self.covers(viewport, p));
            }
            if self.wheel {
                i.smooth_scroll_delta = Vec2::ZERO;
            }
        });
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        viewport: Rect,
        canvas: &mut Canvas,
        g: &V,
        layout: &Geometry,
        active: &str,
    ) {
        let Some(panel) = self.panel(viewport) else {
            self.edges = Edges::default();
            return;
        };
        #[cfg(test)]
        {
            self.last_panel = Some(panel);
        }
        let plan = layout.map.get_or_init(|| Plan::new(g, layout));
        // 这是在主画布和内联编辑器之后注册的独立命中区域。按下后即使
        // 拖出边界也由同一个控件接收，不能变成下面节点的拖动或连线。
        let map = ui.interact(
            panel,
            ui.scope_id().with("minimap"),
            Sense::click_and_drag(),
        );
        let close = Rect::from_min_size(panel.right_top() - vec2(29., 0.), vec2(29., 25.));
        let settings = Rect::from_min_size(panel.min, vec2(34., 25.));
        let button = |p| close.contains(p) || settings.contains(p);
        if let Some(pos) = map.interact_pointer_pos() {
            let at = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
            if map.clicked() && close.contains(at) {
                self.visible = false;
                self.edges = Edges::default();
                self.options = false;
                ui.ctx().request_repaint();
                return;
            }
            if map.clicked() && settings.contains(at) {
                self.options = !self.options;
            }
            let down = map.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
            let pan = !button(at)
                && (down || map.clicked() || map.drag_stopped_by(egui::PointerButton::Primary));
            if pan {
                let offset = viewport.center() - plan.world(panel, pos) * canvas.zoom;
                if canvas.offset != offset {
                    canvas.offset = offset;
                    ui.ctx().request_repaint();
                }
            }
        }
        if let Some(pos) = map.hover_pos() {
            ui.ctx().set_cursor_icon(if button(pos) {
                egui::CursorIcon::PointingHand
            } else {
                egui::CursorIcon::Crosshair
            });
            if !button(pos) {
                let before = (canvas.offset, canvas.zoom);
                ui.input(|i| {
                    for event in &i.events {
                        if let egui::Event::MouseWheel { delta, .. } = event
                            && delta.y != 0.
                        {
                            let z = canvas.zoom * if delta.y > 0. { 1.1 } else { 0.9 };
                            if (0.1..=10.).contains(&z) {
                                canvas.zoom = z;
                                canvas.offset = viewport.center() - plan.world(panel, pos) * z;
                            }
                        }
                    }
                });
                if before != (canvas.offset, canvas.zoom) {
                    ui.ctx().request_repaint();
                }
            }
        }
        let paint = ui.painter_at(panel);
        paint.rect_filled(panel, 8, PANEL);
        let clip = paint.with_clip_rect(panel.shrink(1.));
        let point = |p: Pos2| panel.center() + (p - plan.center) * plan.scale;
        let rect = |r: Rect| Rect::from_min_max(point(r.min), point(r.max));
        if self.groups && !plan.nodes.is_empty() {
            for &(group, c) in &plan.groups {
                let rgb = if self.colors { c } else { BLUE };
                clip.rect_filled(rect(group), 1, rgb.gamma_multiply(0.22));
            }
        }
        if self.links {
            self.edges.paint(&clip, panel, plan);
        } else {
            self.edges = Edges::default();
        }
        let selected = C::from_rgb(154, 197, 255);
        for (idx, (&r, n)) in plan.nodes.iter().zip(list(&g["nodes"])).enumerate() {
            if !r.is_positive() {
                continue;
            }
            let (_, body, unknown) = layout.styles[idx];
            let mut fill = if self.colors {
                body
            } else {
                C::from_rgb(132, 151, 179)
            };
            if self.bypass
                && layout
                    .switches
                    .mode(n, || canvas.output_key(n).unwrap_or_default())
                    == 4
            {
                fill = C::from_rgb(106, 36, 106);
            }
            let r = rect(r);
            clip.rect_filled(r, 0, fill);
            let outline = if self.errors && unknown {
                Some(C::LIGHT_RED)
            } else if canvas.running(n, active) {
                Some(EXECUTION_FILL)
            } else {
                None
            };
            if let Some(c) = outline {
                clip.rect_stroke(r, 0, (1., c), StrokeKind::Outside);
            }
        }
        // 单独沿选区遍历，避免全选数千个节点时逐项 contains 造成平方级开销。
        for &idx in &canvas.selected {
            if let Some(&r) = plan.nodes.get(idx)
                && r.is_positive()
            {
                clip.rect_stroke(rect(r).expand(1.), 1, (1., selected), StrokeKind::Outside);
            }
        }
        // 只裁剪画笔。若直接裁短视口矩形，远离工作区时会凭空多出边线。
        let view = rect(Rect::from_min_max(
            canvas.world(viewport.min),
            canvas.world(viewport.max),
        ));
        clip.rect_filled(view, 0, BLUE.gamma_multiply(0.10));
        clip.rect_stroke(view, 1, (1.4, selected), StrokeKind::Inside);
        for (r, label) in [(settings, "···"), (close, "×")] {
            let hot = map.hover_pos().is_some_and(|p| r.contains(p));
            paint.rect_filled(r.shrink(2.), 5, if hot { EDGE } else { PANEL });
            paint.text(
                r.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(17.),
                FG,
            );
        }
        paint.rect_stroke(panel, 8, (1., EDGE), StrokeKind::Inside);
        #[cfg(test)]
        {
            self.link_toggle = None;
        }
        if let Some(area) = self.options_rect(viewport, panel) {
            ui.interact(
                area,
                ui.scope_id().with("minimap-options"),
                Sense::click_and_drag(),
            );
            ui.painter().rect_filled(area, 7, PANEL);
            ui.painter()
                .rect_stroke(area, 7, (1., EDGE), StrokeKind::Inside);
            let mut options = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("map-prefs")
                    .max_rect(area.shrink(10.))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            options.spacing_mut().item_spacing.y = 6.;
            options.strong("小地图");
            options.checkbox(&mut self.colors, "使用节点原色");
            let links = options.checkbox(&mut self.links, "显示连线");
            if links.changed() {
                ui.ctx().request_repaint();
            }
            #[cfg(test)]
            {
                self.link_toggle = Some(links.rect);
            }
            options.checkbox(&mut self.groups, "显示分组");
            options.checkbox(&mut self.bypass, "标识旁路节点");
            options.checkbox(&mut self.errors, "标识缺失节点");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // 在空画布和异常大分组中也能找到原点附近的工作区，分组不得撑大节点范围。
    #[test]
    fn minimap_empty_sparse_and_object_edges() {
        let mut g =
            json!({"nodes":[],"groups":[{"bounding":[-100000,-50000,200000,100000]}],"links":[]});
        let plan = |g: &V| Plan::new(g, &Geometry::new(g, &V::Null, &[]));
        let empty = plan(&g);
        assert_eq!(empty.center, pos2(50., 50.));
        assert!(empty.scale.is_finite());
        g["nodes"] = json!([
            {"id":2,"type":"EmptyImage","pos":[-100,-50],"size":[100,100]},
            {"id":9,"type":"PreviewImage","pos":[200,150],"size":[100,100]}
        ]);
        g["links"] = json!([
            {"id":1,"origin_id":2,"origin_slot":0,"target_id":9,"target_slot":0,"type":"IMAGE"},
            [2,2,0,15,0,"IMAGE"]
        ]);
        let small = plan(&g);
        assert_eq!(small.center, pos2(100., 100.));
        assert!((small.scale - 0.09).abs() < 1e-6);
        assert_eq!(small.links, [[pos2(0., -30.), pos2(200., 170.)]]);
        assert_eq!(small.groups.len(), 1);
    }
}
