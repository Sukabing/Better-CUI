//! 节点布局、绘制、命中测试共用同一份屏幕坐标。文档保留世界坐标；
//! 缩放不改节点数值，滚轮焦点在缩放前后对应相同的世界点。
use crate::layout::grid::{Grid, Target};
use crate::layout::groups::{Members, Motion as GroupMotion};
use crate::{extensions, graph::*, prompt, route_view::Lines, routes::Piece};
use egui::{
    Align2, Color32 as C, FontId, Painter, Pos2, Rect, Sense, StrokeKind, Ui, Vec2, pos2, vec2,
};
use serde_json::Value as V;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

pub(crate) mod autopan;
mod badges;
pub(crate) mod camera;
pub(crate) mod colors;
pub(crate) mod dense;
mod disconnect_port;
pub(crate) use disconnect_port::disconnect_port;
mod fold;
mod hand;
pub(crate) mod links;
pub(crate) mod lora;
mod marquee;
mod middle;
pub(crate) mod minimap;
pub(crate) mod navigation;
pub(crate) mod numbers;
pub(crate) mod release;
pub(crate) mod resize;
mod slots;
pub(crate) mod spline;
mod touch;
pub(crate) mod triggers;

const FG: C = C::from_rgb(235, 236, 240);
pub(crate) const FAILURE: C = C::from_rgb(255, 90, 97);
const DIM: C = C::from_rgb(171, 177, 192);
pub const BLUE: C = C::from_rgb(103, 165, 255);
pub(crate) const EXECUTION_FILL: C = C::from_rgb(81, 225, 161);
const BG: C = C::from_rgb(21, 23, 28);
fn color(s: &str, default: C) -> C {
    colors::parse_color(s).unwrap_or(default)
}

/// 普通分线和标签悬停回显共用圆点样式，透明度只由线段状态决定。
fn reroute_dot(p: &Painter, at: Pos2, z: f32, tint: C, opacity: f32) {
    let radius = crate::route_view::POINT_RADIUS * z;
    p.circle(
        at,
        radius,
        tint.gamma_multiply(opacity),
        (z, C::from_black_alpha(128).gamma_multiply(opacity)),
    );
    p.circle(
        at,
        radius * 0.8,
        C::from_white_alpha(85).gamma_multiply(opacity),
        (z, C::from_black_alpha(77).gamma_multiply(opacity)),
    );
}
fn wire(s: &str) -> C {
    match s {
        "IMAGE" => C::from_rgb(111, 173, 235),
        "MASK" => C::from_rgb(117, 206, 145),
        "MODEL" => C::from_rgb(188, 158, 243),
        "LATENT" => C::from_rgb(238, 145, 209),
        "CLIP" => C::from_rgb(238, 204, 109),
        "VAE" => C::from_rgb(243, 125, 131),
        "CONDITIONING" => C::from_rgb(240, 158, 86),
        "INT" => C::from_rgb(128, 199, 192),
        _ => DIM,
    }
}
/// 水平三次曲线可能在端点外折返，不能简单连接端点。令 u=2t-1，
/// 曲线在中点两侧的驻点满足 u²=(d-gap)/(3d-gap)。合并重复覆盖的线段，
/// 避免远景中的短连线被细分数十次，也保留反向连线伸出节点的部分。
fn horizontal_span(a: f32, b: f32, d: f32) -> (f32, f32) {
    let gap = b - a;
    if gap >= d {
        return (a, b);
    }
    let mid = (a + b) * 0.5;
    let half = 0.5 * (d - gap) * ((d - gap) / (3. * d - gap)).sqrt();
    (a.min(b).min(mid - half), a.max(b).max(mid + half))
}

pub(crate) fn curve(p: &Painter, a: Pos2, b: Pos2, c: C, width: f32) {
    let d = crate::route_view::port_offset(a, b);
    if (a.y - b.y).abs() < 0.01 {
        let (left, right) = horizontal_span(a.x, b.x, d.x);
        // 平直段可直接截到屏幕外，保留线宽和端帽余量，避免巨大的横向网格。
        let clip = p.clip_rect().expand(2. * width + 4. / p.pixels_per_point());
        let (left, right) = (left.max(clip.left()), right.min(clip.right()));
        if right > left {
            p.line_segment([pos2(left, a.y), pos2(right, a.y)], (width, c));
        }
        return;
    }
    // 对逆向连线也保留水平切线，避免直线穿过端口文字。
    let bezier = egui::epaint::CubicBezierShape::from_points_stroke(
        [a, a + d, b - d, b],
        false,
        C::TRANSPARENT,
        (width, c),
    );
    if width <= 1. && a.distance(b) < 250. {
        // 缩略图里短曲线只占几十个像素，按物理像素指定细分容差。
        // 限制在小于半像素，随 DPI 提升恢复更多细节。
        let points = bezier.flatten(Some(0.4 / p.pixels_per_point()));
        p.add(egui::Shape::line(points, (width, c)));
    } else {
        spline::draw(p, bezier, width);
    }
}
/// 1.5 逻辑点的实心方格在高 DPI 下按物理像素对齐。边界位于两个像素中心之间，
/// 可以直接批量提交实心矩形。低 DPI 下 egui 会用细线近似小矩形，必须保留其覆盖率。
pub(crate) fn grid(p: &Painter, r: Rect, offset: Vec2, spacing: f32, batch: bool) {
    use egui::emath::GuiRounding as _;
    const DOT: f32 = 1.5;
    let dpi = p.pixels_per_point();
    let batch = batch
        // 与 2 像素的细线判定留出浮点余量。超大坐标的亚像素量化精度
        // 会下降，沿用原路径，避免改变整个网格的精度选择或瓦片分支。
        && dpi >= 1.375
        && r.max.to_vec2().max_elem() * dpi <= 4096.
        && p.ctx().tessellation_options(|o| {
            o.round_rects_to_pixels && o.feathering && o.feathering_size_in_pixels == 1.
        });
    let mut mesh = egui::Mesh::default();
    let first = r.min
        + vec2(
            (offset.x - r.left()).rem_euclid(spacing),
            (offset.y - r.top()).rem_euclid(spacing),
        );
    // 原版会逐个裁掉视口外的形状，合成网格后只能整体裁剪。边缘仍按单个
    // 矩形处理，保留半像素裁剪和羽化覆盖。网点间距至少 17，彼此不会相交。
    let inner = p.clip_rect().shrink(2.);
    let color = C::from_gray(56);
    // 保留逐次累加，避免乘法使半像素处向另一侧取整。原路径维持列优先，
    // 批量路径按行排列，使渲染线程能跳过与当前条带不相交的整段索引。
    let (start, end) = if batch {
        (first, r.max)
    } else {
        (pos2(first.y, first.x), pos2(r.bottom(), r.right()))
    };
    let mut outer = start.y;
    while outer < end.y {
        let mut along = start.x;
        while along < end.x {
            let at = if batch {
                pos2(along, outer)
            } else {
                pos2(outer, along)
            };
            let rect = Rect::from_center_size(at, Vec2::splat(DOT));
            if batch && inner.contains_rect(rect) {
                mesh.add_colored_rect(rect.round_to_pixels(dpi), color);
            } else {
                p.rect_filled(rect, 0, color);
            }
            along += spacing;
        }
        outer += spacing;
    }
    if !mesh.indices.is_empty() {
        p.add(mesh);
    }
}

fn label(p: &Painter, at: Pos2, s: &str, size: f32, c: C, right: bool) {
    if size < 5.0 {
        return;
    }
    let a = if right {
        Align2::RIGHT_CENTER
    } else {
        Align2::LEFT_CENTER
    };
    let line: String = s.chars().take(96).take_while(|c| *c != '\n').collect();
    p.text(at, a, line, FontId::proportional(size.round().min(52.)), c);
}
/// 参数名和值按字形宽度分配一行。两侧都很长时保留名称开头及值的末尾，
/// 例如模型文件名和分辨率。返回是否裁切，让悬停提示只在必要时出现。
fn widget_line(
    p: &Painter,
    row: Rect,
    z: f32,
    name: &str,
    value: String,
    swatch: Option<C>,
) -> bool {
    let inner = row.shrink2(vec2(8. * z, 0.));
    if 12. * z < 5. || !inner.is_positive() || !p.clip_rect().intersects(inner) {
        return true;
    }
    let font = |size: f32| FontId::proportional((size * z).round().min(52.));
    let key = p.layout_no_wrap(
        name.chars().take(96).take_while(|&c| c != '\n').collect(),
        font(11.5),
        DIM,
    );
    let text = p.layout_no_wrap(value, font(12.), FG);
    let gap = if name.is_empty() {
        0.
    } else {
        (7. * z).min(inner.width())
    };
    let space = inner.width() - gap;
    let dot = if swatch.is_some() { 16. * z } else { 0. };
    let need = text.size().x + dot;
    // 最多保留约一半给较长的名称，较短一侧的余量交还另一侧。
    let split = key.size().x.min((space - need).max(space * 0.45));
    let left = Rect::from_min_max(inner.min, pos2(inner.left() + split, inner.bottom()));
    let right = Rect::from_min_max(pos2(left.right() + gap, inner.top()), inner.max);
    let at = Align2::LEFT_CENTER
        .anchor_size(inner.left_center(), key.size())
        .min;
    let clipped = key.size().x > left.width() + 0.1 || need > right.width() + 0.1;
    if !name.is_empty() {
        p.with_clip_rect(left).galley(at, key, DIM);
    }
    let q = p.with_clip_rect(right);
    let end = Align2::RIGHT_CENTER
        .anchor_size(inner.right_center(), text.size())
        .min;
    if let Some(color) = swatch
        && need <= right.width()
    {
        q.circle_filled(pos2(end.x - 10. * z, inner.center().y), 5. * z, color);
    }
    q.galley(end, text, FG);
    clipped
}

/// 提示词框和插槽沿同一条基线对齐。缩小、拖动和调节高度时一起重算。
fn prompt_step(height: f32, offset: usize) -> f32 {
    ((height - 49. - 22. * offset as f32) / 5.).max(22.)
}

/// 用线段绘制图钉，避开平台字体缺少图标字形或彩色 emoji 走不同渲染路径的问题。
fn pin_icon(p: &Painter, center: Pos2, z: f32) {
    if z < 0.36 {
        return;
    }
    let color = C::from_rgb(247, 199, 109);
    let point = |x, y| center + vec2(x, y) * z;
    let stroke = (1.65 * z, color);
    for (a, b) in [
        ((-4., -6.), (4., -6.)),
        ((-2.5, -6.), (-2.5, -1.)),
        ((2.5, -6.), (2.5, -1.)),
        ((-2.5, -1.), (-5., 2.)),
        ((2.5, -1.), (5., 2.)),
        ((-5., 2.), (5., 2.)),
        ((0., 2.), (0., 7.)),
    ] {
        p.line_segment([point(a.0, a.1), point(b.0, b.1)], stroke);
    }
}

fn collapsed(n: &V) -> bool {
    n["flags"]["collapsed"] == true
}
pub fn bounds(n: &V) -> Rect {
    bounds_with(n, &V::Null, &[])
}

/// 给折叠节点使用与标题绘制相同的插件目录和子图定义。离线计算也能还原内置译名。
fn bounds_with(n: &V, catalog: &V, definitions: &[V]) -> Rect {
    let [x, y] = pair(&n["pos"]);
    if !collapsed(n) && rg_route::compact(n, catalog) {
        return Rect::from_min_size(pos2(x, y), Vec2::from(rg_route::size(n)));
    }
    let [w, h] = crate::board::size(n);
    // 旧版分线节点没有标题栏，pos 指向整个胶囊的左上角。
    if n["type"] == "Reroute" && !collapsed(n) {
        return Rect::from_min_size(pos2(x, y), vec2(w.max(30.), h.max(26.)));
    }
    let size = if collapsed(n) {
        let label = instance_title(n, definitions)
            .unwrap_or_else(|| title(n, crate::controls::editor_meta(n, catalog)));
        vec2(fold::width(label, w), 30.)
    } else {
        vec2(w.max(60.), 30. + h.max(22.))
    };
    Rect::from_min_size(pos2(x, y - 30.), size)
}
// 边界也参与适应视图和命中检测。旧文档可能沿用新增接口前的高度。
pub(crate) fn boundary_rect(g: &V, name: &str) -> Option<Rect> {
    let b = &g[name]["bounding"];
    if list(b).len() < 4 {
        return None;
    }
    let ports = if name == "inputNode" {
        "inputs"
    } else {
        "outputs"
    };
    Some(Rect::from_min_size(
        pos2(num(&b[0]), num(&b[1])),
        vec2(
            num(&b[2]).max(96.),
            num(&b[3]).max(58. + 22. * list(&g[ports]).len() as f32),
        ),
    ))
}
#[derive(Clone, Copy)]
struct Port {
    idx: Option<usize>,
    slot: usize,
    out: bool,
    at: Pos2,
}
#[derive(Clone, Copy)]
enum Drag {
    Pan,
    // Ctrl+Shift 从按下时的倍率和屏幕坐标计算缩放。独立状态防止拖动触发框选。
    Zoom(Pos2, f32),
    Fixed,
    Nodes,
    // 按下时即生成副本。只有文档提交成功后才允许后续移动，失败时
    // 仍吃掉本次拖动，避免原选区被误移动或触发点击。
    CloneNode {
        last: Pos2,
        copy: Option<usize>,
    },
    Group,
    Lora(lora::Hold),
    Box(crate::boxes::Hold),
    Number {
        index: usize,
        slot: usize,
        rule: numbers::Rule,
        motion: numbers::Motion,
    },
    GroupSize {
        index: usize,
        start: Pos2,
        size: Vec2,
        edited: bool,
    },
    Resize(resize::Hold),
    Boundary(&'static str),
    Wire(LinkStart, Pos2),
    Select(Pos2, bool),
}

/// 标题圆点只切换该节点，快捷键则作用于选区和共享定义。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StateChange {
    One(usize),
    Collapse,
    Pin,
    Bypass,
    Mute,
}

pub fn pinned(n: &V) -> bool {
    n["flags"]["pinned"] == true
}

pub use crate::relink::LinkStart;
#[path = "wiring.rs"]
mod wiring;

pub enum Action {
    HideWires,
    DeleteWires,
    LinkAppearance(V, presentation::Change),
    AddPreview(usize, usize),
    ExtractParameter(usize, usize),
    BoxEdit(usize, Option<usize>),
    BoxDrag(crate::boxes::Hold, Pos2, bool),
    RunSelected,
    Checkpoint,
    CloneNode(usize, Vec2),
    Bend(Piece, Pos2),
    Branch(Piece, bool, Endpoint),
    RouteType(usize),
    Move(Vec2),
    GroupMove(Arc<Members>, Vec2),
    GroupEdit(usize),
    GroupSize(usize, Vec2),
    Color(colors::Preset),
    StepChoice(usize, usize, i32),
    Adjust(usize, usize, numbers::Rule, i32),
    GroupNew(Grid),
    FitGroup(usize, Grid),
    FitNodes,
    Place(crate::layout::Placement, Option<usize>),
    Snap(Target, f32),
    Resize(usize, Pos2, Vec2),
    State(StateChange),
    Open(usize),
    Search(Pos2),
    ReleaseLink(release::Wire, release::Behavior, usize),
    DropMoved(Vec<V>),
    MiddleReroute(Endpoint, bool, Pos2),
    Park(LinkStart, Pos2),
    Join(u64, u64, Endpoint),
    AddNote(&'static str, Pos2),
    Promote(usize, usize, bool),
    Ports(bool, usize),
    Pack,
    Unpack,
    MoveBoundary(&'static str, Vec2),
    Connect(Endpoint, Endpoint),
    Relink(LinkStart, Endpoint),
    Detach(V),
    // Ctrl+Alt 操作的是端口上的全部连接，包含未绘制的隐藏边和已有线头。
    DisconnectPort(usize, usize, bool),
    // 剪切沿用原有的纯移除行为，不能在移动一组节点时顺便改接原图。
    Cut,
    Delete,
    Preview(String, crate::gallery::GridHit),
    Inspect,
    Upstream(usize),
    Mask(usize),
    Upload(usize),
    Media(usize),
    Widget(usize, usize, Pos2),
    UpdateInputs(usize),
    ManualSeed(usize, bool),
    Director(usize, Option<usize>),
    RgSeed(usize, crate::rgseed::Button),
    ToggleLora(usize, usize),
    LoraWeight(usize, usize, extensions::Weight),
    LoraList(usize, extensions::list_edit::Edit),
    Trigger(usize, usize, triggers::Edit),
    SyncTriggers(usize),
}
/// 当前图的世界坐标和显示摘要快照，不持有 JSON 引用或纹理。
/// 相机移动只投影坐标，节点或目录改变时由 App 统一使快照失效。
pub struct Geometry {
    pub(crate) rects: Vec<Rect>,
    ports: Vec<Port>,
    links: Lines,
    // 旧链换源后边上的 type 可能仍为历史值，颜色只在布局更新时重新计算。
    route_colors: HashMap<usize, C>,
    // 按当前画布下标缓存，空集合代表整个节点或其内部实例出错。
    pub(crate) failures: HashMap<usize, std::collections::BTreeSet<String>>,
    extent: Rect,
    styles: Vec<(C, C, bool)>,
    choices: HashMap<(usize, usize), crate::controls::Choice>,
    numbers: HashMap<(usize, usize), numbers::Rule>,
    map: std::cell::OnceCell<minimap::Plan>,
    switches: crate::switches::Plan,
    moss: HashMap<usize, crate::moss::View>,
    forms: HashMap<usize, crate::multiline::Layout>,
    directors: HashMap<usize, crate::director::View>,
    boards: HashMap<usize, crate::board::View>,
    pub(crate) bindings: crate::batch_io::Bindings,
    // 与工作流快照同时失效。不可见便签不解析，移动相机与滚动不重复解析。
    notes: HashMap<usize, std::cell::OnceCell<crate::notes::Document>>,
    // 浏览器会从实例中省略未连线的 widget，显示名称还保留在共享定义中。
    aliases: HashMap<String, HashMap<String, String>>,
    // 画布布局失效时更新，滚动画布无需反复遍历子图定义表。
    instance_titles: HashMap<usize, String>,
    // 端口、参数步进和绘制共用一份字段次序。只持有名称，不留控件值、
    // 节点副本或模型列表。切换目录、文档和子图时随布局一起释放。
    widget_names: Vec<Vec<String>>,
    widget_rows: Vec<slots::Rows>,
    instance_text: std::collections::HashSet<usize>,
    // 只存已收到的完整执行 ID，画布与查看器共享同一批 CPU 纹理。
    pub(crate) exposed: HashMap<usize, Vec<String>>,
}
/// 先按来源分区，每个来源再由 Gallery 绘制自身的批次。两个来源上下排列，
/// 避免窄实例里缩略图被挤成细条。扩展节点高度和命中测试用同一套网格。
fn preview_grid(count: usize) -> (f32, f32) {
    let cols = if count <= 2 {
        1
    } else {
        (count as f32).sqrt().ceil() as usize
    };
    (cols as f32, count.div_ceil(cols) as f32)
}
impl Geometry {
    /// 缓存每个实例的状态开关结果。仅浏览旧图时也显示实际执行模式，
    /// 无需在每帧解析控制链，更不必提前改写文件里的 mode。
    pub fn with_switches(mut self, doc: &V) -> Self {
        self.switches = crate::switches::Plan::read(doc).unwrap_or_default();
        self
    }
    /// 紧凑工作流可能只留出参数行的空间。在收到实际帧后扩大显示矩形，
    /// 采样器和子图预览只扩大显示矩形，不改写保存的 size，也不移动插槽。
    pub fn with_previews(
        mut self,
        g: &V,
        canvas: &Canvas,
        gallery: &crate::gallery::Gallery,
        defs: &[V],
    ) -> Self {
        if gallery.nodes.is_empty() {
            return self;
        }
        for (i, n) in list(&g["nodes"]).iter().enumerate() {
            if collapsed(n) {
                continue;
            }
            let sampler = matches!(
                text(&n["type"]),
                "KSampler" | "KSamplerAdvanced" | "SamplerCustom" | "SamplerCustomAdvanced"
            );
            if !sampler && list(&n["properties"]["previewExposures"]).is_empty() {
                continue;
            }
            let Some(id) = canvas.output_key(n) else {
                continue;
            };
            let mut sources = if sampler {
                vec![id]
            } else {
                crate::exposures::paths(n, defs, &id)
            };
            sources.retain(|k| {
                gallery
                    .nodes
                    .get(k)
                    .is_some_and(|frames| !frames.is_empty())
            });
            let Some(first) = sources.first() else {
                continue;
            };
            let frame = &gallery.nodes[first][0];
            let count = sources.len();
            if !sampler {
                self.exposed.insert(i, sources);
            }
            let r = &mut self.rects[i];
            let [width, height] = frame.thumb.resolution();
            let fields = &n["widgets_values"];
            let rows = fields
                .as_object()
                .map_or_else(|| list(fields).len(), |map| map.len());
            // 多参数子图可能已经用余下空间排版了提升的文本框。预览另起一行，
            // 沿用编辑前后的端口位置，不能让新到的采样帧盖住光标。
            let top = self
                .forms
                .get(&i)
                .map_or(self.widget_rows[i].y(rows) + 4., |form| form.height + 10.);
            let (columns, lines) = preview_grid(count);
            if r.height() - top < 80. * lines {
                let extra = ((r.width() - 20.) / columns * height as f32 / width.max(1) as f32)
                    .clamp(100., 300.)
                    * lines;
                r.max.y = r.min.y + top + extra;
                self.extent = self.extent.union(*r);
            }
        }
        self
    }
    /// 原版曲线对照需要连同节点布局一起回放。只在测试中移出几何数据，
    /// 正常画布始终保留整份缓存，端口、曲线与命中测试同一帧失效。
    #[cfg(test)]
    pub(crate) fn into_lines(self) -> Lines {
        self.links
    }

    /// 插入节点时将选定的端口对齐到放手点。复用画布的控件布局和端口可见性。
    pub fn socket_position(&self, idx: usize, out: bool, slot: usize) -> Option<Pos2> {
        self.ports
            .iter()
            .find(|p| p.idx == Some(idx) && p.out == out && p.slot == slot)
            .map(|p| p.at)
    }
    pub fn new(g: &V, catalog: &V, definitions: &[V]) -> Self {
        let mut aliases = HashMap::new();
        for def in definitions {
            let labels: HashMap<_, _> = list(&def["inputs"])
                .iter()
                .filter_map(|p| {
                    let label = p["label"].as_str().filter(|s| !s.is_empty())?;
                    Some((key(&p["name"]), label.to_owned()))
                })
                .collect();
            if !labels.is_empty() {
                aliases.insert(key(&def["id"]), labels);
            }
        }
        let nodes = list(&g["nodes"]);
        let mut sockets = HashMap::new();
        let mut ports = Vec::new();
        // 51 项权重与摘要仅在图变化时计算，平移和缩放复用浮点值及可见性。
        let moss: HashMap<_, _> = nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n["type"] == crate::moss::CLASS)
            .filter_map(|(i, n)| {
                crate::moss::View::read(n, crate::controls::editor_meta(n, catalog)).map(|v| (i, v))
            })
            .collect();
        // 子图实例还需要共享定义恢复未接线的提升控件。普通节点也在此
        // 解析一次，包括动态分支和被排序的目录，平移缩放时无需重复展开。
        let mut instances = std::collections::HashSet::new();
        let widget_names: Vec<_> = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| {
                if let Some(def) = definitions.iter().find(|d| d["id"] == n["type"]) {
                    instances.insert(i);
                    prompt::instance_names(def, n)
                } else if collapsed(n) {
                    Vec::new()
                } else {
                    prompt::names(n, crate::controls::editor_meta(n, catalog))
                }
            })
            .collect();
        let instance_fields = |i: usize| instances.contains(&i).then(|| &widget_names[i]);
        let widget_rows: Vec<_> = nodes.iter().map(slots::Rows::new).collect();
        let mut forms = HashMap::new();
        let rects: Vec<_> = nodes
            .iter()
            .enumerate()
            .map(|(idx, n)| {
                let mut r = bounds_with(n, catalog, definitions);
                let inherited = crate::primitive::meta(g, n, catalog);
                if !collapsed(n)
                    && let Some(form) = widget_rows[idx]
                        .text_form(n, &widget_names[idx], r.height())
                        .or_else(|| {
                            crate::multiline::Layout::read(
                                n,
                                inherited
                                    .as_ref()
                                    .unwrap_or_else(|| crate::controls::editor_meta(n, catalog)),
                                r.height(),
                            )
                        })
                        .or_else(|| {
                            crate::multiline::Layout::instance(
                                n,
                                instance_fields(idx)?,
                                definitions,
                                catalog,
                                r.height(),
                            )
                        })
                {
                    r.max.y = r.min.y + form.height;
                    forms.insert(idx, form);
                }
                if !collapsed(n)
                    && let Some(view) = moss.get(&idx)
                {
                    r.max.y = r.max.y.max(r.top() + 30. + view.height(n));
                    r.max.x = r.max.x.max(r.left() + 440.);
                }
                if crate::kj::multi(text(&n["type"])) && !collapsed(n) {
                    let height = crate::kj::min_height(n, &catalog[text(&n["type"])]);
                    r.max.y = r.max.y.max(r.min.y + 30. + height);
                }
                if !collapsed(n) {
                    r.max.y = r
                        .max
                        .y
                        .max(r.top() + widget_rows[idx].minimum(n, &widget_names[idx]));
                    let min =
                        crate::controls::min_height(n, crate::controls::editor_meta(n, catalog));
                    if min > 0. {
                        r.max.y = r.max.y.max(r.min.y + 30. + min);
                    }
                }
                if n["type"] == crate::vhs::COMBINE && !collapsed(n) {
                    let min = crate::vhs::min_height(n, &catalog[crate::vhs::COMBINE]) + 30.;
                    r.max.y = r.max.y.max(r.min.y + min);
                }
                r
            })
            .collect();
        for (idx, n) in nodes.iter().enumerate() {
            let rect = rects[idx];
            let fields = &widget_names[idx];
            for (out, name) in [(true, "outputs"), (false, "inputs")] {
                let mut plain = 0;

                let offset = list(&n["inputs"])
                    .iter()
                    .filter(|p| !p["widget"].is_object())
                    .count()
                    .max(list(&n["outputs"]).len());
                for (i, port) in list(&n[name]).iter().enumerate() {
                    if !out && n["type"] == "ImageCompare" && port["name"] == "compare_view" {
                        continue;
                    }
                    if !out
                        && port["name"] == crate::kj::BUTTON
                        && crate::kj::multi(text(&n["type"]))
                        && port["link"].is_null()
                    {
                        continue;
                    }
                    // 显式定位的端口不占用普通插槽的行号。每一侧独立计数。
                    let local = slots::explicit(port);
                    let widget = !out && port["widget"].is_object();
                    let y = if collapsed(n) || local.is_some() {
                        0.
                    } else if widget {
                        let name = text(&port["widget"]["name"]);
                        let meta = crate::controls::editor_meta(n, catalog);
                        let hidden = |k: &str| {
                            extensions::hidden(k)
                                || prompt::spec(meta, k)[1]["hidden"] == true
                                || crate::impact::hidden(n, k)
                                || crate::filename::hidden(n, fields, k)
                                || moss.get(&idx).is_some_and(|v| v.hidden(n, k))
                        };
                        if hidden(name) && port["link"].is_null() {
                            continue;
                        }
                        let row = fields
                            .iter()
                            .filter(|k| forms.contains_key(&idx) || !hidden(k))
                            .position(|k| k == name)
                            .unwrap_or(i);
                        let top = 22. * offset as f32;
                        if let Some(entry) = forms.get(&idx).and_then(|f| f.rows.get(row)) {
                            entry.y
                        } else if n["type"] == extensions::PROMPTS {
                            49. + top + prompt_step(rect.height(), offset) * row as f32
                        } else if n["type"] == "TextToList" && name == "delimiter" {
                            (rect.height() - 38.).max(49. + top)
                        } else if extensions::lora_list(text(&n["type"])) {
                            51. + top + 30. * row as f32
                        } else {
                            widget_rows[idx].y(row)
                                + if row > 2 && moss.contains_key(&idx) {
                                    crate::moss::CHART
                                } else {
                                    0.
                                }
                        }
                    } else {
                        plain += 1;
                        slots::socket_y(plain - 1)
                    };
                    let at = pos2(
                        slots::x(rect, out),
                        if widget {
                            (rect.top() + y).min(rect.bottom() - 5.)
                        } else {
                            rect.top() + y
                        },
                    );
                    let at = if collapsed(n) {
                        // 折叠后的连线共用标题边缘。保留所有槽位的锚点以供重连，
                        // 但未连接控件不能画到折叠圆点上或盖住其它连线的端口。
                        pos2(
                            if out { rect.right() } else { rect.left() },
                            rect.center().y,
                        )
                    } else if let Some(delta) = local {
                        let [x, y] = pair(&n["pos"]);
                        pos2(x, y) + delta
                    } else if rg_route::compact(n, catalog) {
                        slots::rg_route(n, rect, out)
                    } else if n["type"] == "Reroute" {
                        pos2(
                            if out {
                                rect.right() - 9.
                            } else {
                                rect.left() + 10.
                            },
                            rect.top() + 14.,
                        )
                    } else {
                        at
                    };
                    sockets.insert((key(&n["id"]), out, i), at);
                    if collapsed(n)
                        && if out {
                            list(&port["links"]).is_empty()
                        } else {
                            port["link"].is_null()
                        }
                    {
                        continue;
                    }
                    ports.push(Port {
                        idx: Some(idx),
                        slot: i,
                        out,
                        at,
                    });
                }
            }
        }
        let mut extent = Rect::NOTHING;
        for &rect in &rects {
            extent = extent.union(rect);
        }
        for group in list(&g["groups"]) {
            // F 适应时给标题留出空间，特别是画布最上方的分组必须仍可点选。
            let b = &group["bounding"];
            let rect =
                Rect::from_min_size(pos2(num(&b[0]), num(&b[1])), vec2(num(&b[2]), num(&b[3])));
            if rect.is_positive() && rect.is_finite() {
                extent = extent.union(rect);
            }
        }
        for name in ["inputNode", "outputNode"] {
            if let Some(r) = boundary_rect(g, name) {
                extent = extent.union(r);
            }
        }
        if !extent.is_positive() {
            extent = Rect::from_center_size(Pos2::ZERO, vec2(640., 400.));
        }

        // 这里仅登记真实接口，界面的“新增”端口不允许成为已有连线的落点。
        for (out, name, fields) in [
            (true, "inputNode", "inputs"),
            (false, "outputNode", "outputs"),
        ] {
            if let Some(rect) = boundary_rect(g, name) {
                for i in 0..list(&g[fields]).len() {
                    sockets.insert(
                        (key(&g[name]["id"]), out, i),
                        pos2(
                            if out { rect.right() } else { rect.left() },
                            rect.top() + 36. + 22. * i as f32,
                        ),
                    );
                }
            }
        }
        let mut route_colors = HashMap::new();
        let mut edge_colors = HashMap::new();
        for chain in legacy::chains(g) {
            let tint = wire(&chain.label);
            route_colors.extend(chain.members.into_iter().map(|i| (i, tint)));
            edge_colors.extend(chain.edges.into_iter().map(|i| (i, tint)));
        }
        let mut links = Vec::new();
        for (idx, l) in list(&g["links"]).iter().enumerate() {
            let point = |a, b, out| {
                sockets
                    .get(&(key(slot(l, a)), out, slot(l, b).as_u64()? as usize))
                    .copied()
            };
            // 即使端点丢失也保留占位，路径和上下文菜单使用原文件中的边序号。
            links.push(point(1, 2, true).zip(point(3, 4, false)).map(|(a, b)| {
                (
                    a,
                    b,
                    edge_colors
                        .get(&idx)
                        .copied()
                        .unwrap_or_else(|| wire(text(slot(l, 5)))),
                )
            }));
        }
        let links = Lines::build(g, &links, |id, out, i| {
            let pos = sockets.get(&(key(id), out, i))?;
            let n = nodes.iter().find(|n| &n["id"] == id)?;
            Some((
                *pos,
                wire(text(&n[if out { "outputs" } else { "inputs" }][i]["type"])),
            ))
        });
        for m in &links.marks {
            extent = extent.union(Rect::from_center_size(m.pos, Vec2::splat(20.)));
        }
        let styles = nodes
            .iter()
            .map(|n| {
                let header = color(text(&n["color"]), C::from_rgb(54, 58, 68));
                let body = color(text(&n["bgcolor"]), C::from_rgb(42, 45, 53));
                let unknown = crate::compat::unknown(n, catalog, definitions);
                // 只覆盖绘制样式，刷新目录后恢复用户保存的颜色。缩略视图复用同一标题色。
                let header = if unknown {
                    C::from_rgb(135, 55, 58)
                } else {
                    header
                };
                (header, body, unknown)
            })
            .collect();
        let mut choices = HashMap::new();
        Self {
            rects,
            ports,
            links,
            route_colors,
            failures: HashMap::new(),
            extent,
            styles,
            numbers: numbers::cache(g, definitions, catalog, &widget_names, &mut choices),
            choices,
            map: Default::default(),
            switches: Default::default(),
            moss,
            bindings: crate::batch_io::bindings(g, catalog),
            directors: nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| crate::director::known(n))
                .filter_map(|(i, n)| crate::director::View::read(n).map(|v| (i, v)))
                .collect(),
            boards: nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n["type"] == crate::board::CLASS)
                .filter_map(|(i, n)| {
                    crate::board::View::new(n, &catalog[crate::board::CLASS]).map(|v| (i, v))
                })
                .collect(),
            forms,
            notes: nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| crate::notes::TYPES.contains(&text(&n["type"])))
                .map(|(i, _)| (i, Default::default()))
                .collect(),
            aliases,
            exposed: HashMap::new(),
            instance_text: nodes
                .iter()
                .enumerate()
                .filter_map(|(i, n)| {
                    let names = instance_fields(i)?;
                    let [name] = names.as_slice() else {
                        return None;
                    };
                    crate::subgraph::bindings::resolve(definitions, n, name, catalog)?
                        .multiline()
                        .then_some(i)
                })
                .collect(),
            widget_names,
            widget_rows,
            instance_titles: nodes
                .iter()
                .enumerate()
                .filter_map(|(idx, n)| instance_title(n, definitions).map(|s| (idx, s.to_owned())))
                .collect(),
        }
    }
}
/// 仅本帧有效的文本区。控件和只读预览共享同一套变换，避免缩放时点击命中错行。
#[derive(Clone, Copy)]
pub(crate) struct TextField {
    pub node: usize,
    pub slot: usize,
    pub rect: Rect,
    pub font: f32,
    pub structured: bool,
}

/// ShowText 保存的结果可能是一整批字符串。沿用原有的换行和 Unicode
/// 标量计数，取够即停，避免画布每帧复制长文本和未显示的其余批次。
fn show_excerpt(value: &V) -> String {
    const LIMIT: usize = 1200;
    if let Some(batch) = value.as_array() {
        batch
            .iter()
            .enumerate()
            .flat_map(|(i, item)| {
                (i > 0)
                    .then_some('\n')
                    .into_iter()
                    .chain(text(item).chars())
            })
            .take(LIMIT)
            .collect()
    } else {
        text(value).chars().take(LIMIT).collect()
    }
}

/// 字体图集按字形与字号缓存位图。连续缩放时只对绘制用的字号按四分之一
/// 物理像素取整，误差不超过 1/8 像素。size 已包含画布缩放，DPI 来自当前
/// 窗口。编辑阈值、节点边界和热区仍用原始逻辑坐标，不随字号分档而跳动。
pub(crate) fn zoom_font(size: f32, pixels_per_point: f32) -> FontId {
    let bins = pixels_per_point * 4.;
    let steps = (size * bins).round();
    // 全图适配最小可缩至 0.005 倍。极小字号不可舍入成零，保留原值。
    FontId::proportional(if steps > 0. { steps / bins } else { size })
}

fn show_font(zoom: f32, pixels_per_point: f32) -> FontId {
    zoom_font(13. * zoom, pixels_per_point)
}

/// 预览只排版可能进入可见区的行。多留两行容纳字体基线和折行差异，避免在被
/// 裁剪的长提示词上反复生成大量不可见三角形。进入编辑态时始终使用完整原文。
fn preview(p: &Painter, area: Rect, s: &str, size: f32, color: C, limit: usize) {
    if !area.is_positive() || !area.intersects(p.clip_rect()) {
        return;
    }
    #[cfg(feature = "metrics")]
    let _span = crate::probe::text_time::start();
    let font = zoom_font(size, p.pixels_per_point());
    let max_rows = (area.height() / font.size).ceil() as usize + 2;
    let mut job =
        egui::text::LayoutJob::simple(s.chars().take(limit).collect(), font, color, area.width());
    job.wrap.max_rows = max_rows;
    job.wrap.overflow_character = None;
    let text = p.layout_job(job);
    p.with_clip_rect(area.intersect(p.clip_rect()))
        .galley(area.min, text, color);
}

pub struct Canvas {
    pub(crate) fields: Vec<TextField>,
    pub(crate) editing: Option<Rect>,
    pub prefix: Option<String>,
    pub zoom: f32,
    pub offset: Vec2,
    pub fit: bool,
    // 仅节点库的临时预览省略底色与网格，避免用第二层背景盖住主图。
    pub(crate) transparent: bool,
    // 视口动画只属于当前画布，切换工作流或进入子图时不能继续驱动另一张图。
    camera: camera::Motion,
    pub probe: Option<f32>,
    // 只有诊断画布需要区分来源标签和底下的图片，按完整节点路径记录本帧遮挡。
    #[cfg(all(windows, feature = "metrics"))]
    pub(crate) source_badges: HashMap<String, Rect>,
    pub hover_media: Option<(String, usize)>,
    pub selected: Vec<usize>,
    pub center: Pos2,
    // 供下一批原生触摸事件判定起点。折叠、切换标签或挂起时不得沿用旧视口。
    pub(crate) viewport: Rect,
    navigation: touch::Navigation,
    /// 搜索定位在布局完成后执行，避免侧栏或窗口尺寸变化导致目标偏离中心。
    pub focus_node: Option<usize>,
    pub points: std::collections::HashSet<u64>,
    pub(crate) wires: Option<marquee::Selection>,
    // 显式选择的框独立于节点、分线点和拖动时临时收集的成员。
    // 有序下标让非连续多选复制到新图后仍保留原来的框绘制顺序。
    groups: BTreeSet<usize>,
    // 滚动和链接确认是临时视图状态，不进入 JSON 和撤销栈。
    pub(crate) note_scroll: HashMap<String, f32>,
    note_areas: Vec<(usize, Rect)>,
    pub(crate) triggers: triggers::State,
    lora_scroll: HashMap<String, usize>,
    pub(crate) note_link: Option<std::sync::Arc<str>>,
    menu_position: Pos2,
    // 子菜单展开后指针已经离开节点，固定使用右击当帧的基准。
    menu_node: Option<usize>,
    menu_segment: Option<(Piece, Pos2)>,
    menu_link: Option<V>,
    pub(crate) rename_link: Option<badges::Rename>,
    // 只允许两次都命中同一空输入。第一次点在有线的插槽上会触发原有断线操作。
    empty_click: Option<(V, usize)>,
    middle_press: Option<middle::Press>,
    // 已有输入线一旦被拖出 35 单位的断开圆，再拖回来也按远处松线处理。
    left_disconnect_zone: bool,
    // 菜单和搜索尚未确认时，以松手点继续绘制预览，不能真的写入文档。
    pub(crate) pending_link: Option<release::Wire>,
    /// 最近一帧悬停回显的边序号、线段数和临时圆点数。只读诊断，不参与后续命中。
    pub(crate) revealed: Option<(usize, usize, usize)>,
    // 鼠标按下时的 Ctrl 决定是否框选。起拖后再按 Ctrl 只暂停携带组内成员。
    group_press_ctrl: bool,
    // egui 超过阈值才开始拖动。端口方向和追加选区取决于按下时的键，
    // 吸附和保留悬空线则仍读取松手时的键。
    press_modifiers: egui::Modifiers,
    // 记录按下时的端口。断线后布局可能改变，松手不能再次触发下层控件。
    break_press: Option<Port>,
    group_motion: Option<GroupMotion>,
    edge_pan: autopan::Clock,
    drag: Option<Drag>,
}
impl Default for Canvas {
    fn default() -> Self {
        Self {
            fields: vec![],
            editing: None,
            prefix: Some(String::new()),
            zoom: 1.,
            offset: Vec2::ZERO,
            fit: true,
            transparent: false,
            camera: Default::default(),
            probe: None,
            #[cfg(all(windows, feature = "metrics"))]
            source_badges: HashMap::new(),
            hover_media: None,
            selected: vec![],
            center: Pos2::ZERO,
            viewport: Rect::NOTHING,
            navigation: Default::default(),
            focus_node: None,
            points: Default::default(),
            wires: None,
            groups: BTreeSet::new(),
            note_scroll: Default::default(),
            note_areas: vec![],
            triggers: Default::default(),
            lora_scroll: Default::default(),
            note_link: None,
            menu_position: Pos2::ZERO,
            menu_node: None,
            menu_segment: None,
            menu_link: None,
            rename_link: None,
            empty_click: None,
            middle_press: None,
            left_disconnect_zone: false,
            pending_link: None,
            revealed: None,
            group_press_ctrl: false,
            press_modifiers: egui::Modifiers::NONE,
            break_press: None,
            group_motion: None,
            edge_pan: Default::default(),
            drag: None,
        }
    }
}
impl Canvas {
    /// 预览和执行状态按实例路径匹配，连线仍然使用当前图内的局部 ID。
    pub fn output_key(&self, n: &V) -> Option<String> {
        self.prefix
            .as_ref()
            .map(|prefix| format!("{prefix}{}", key(&n["id"])))
    }
    /// 主画布与缩略图都要匹配实例分隔符，不能在 #10:3 执行时误亮 #1。
    fn running(&self, n: &V, active: &str) -> bool {
        !active.is_empty()
            && self.output_key(n).is_some_and(|id| {
                active == id
                    || active
                        .strip_prefix(&id)
                        .is_some_and(|tail| tail.starts_with(':'))
            })
    }
    /// 输入预览随文件名而不是节点编号变化，撤销上传不会显示新文件的像素。
    pub fn preview_key(&self, n: &V) -> Option<String> {
        if n["type"] == "LoadImage" || crate::upload::media_field(text(&n["type"])).is_some() {
            Some(crate::gallery::input_key(crate::upload::input_name(n)))
        } else {
            self.output_key(n)
        }
    }
    /// 只允许操作单个框的命令（例如贴合内容）不能误取多选中的第一个框。
    pub fn group_selection(&self) -> Option<usize> {
        if self.groups.len() == 1
            && self.selected.is_empty()
            && self.points.is_empty()
            && self.wires.is_none()
        {
            self.groups.first().copied()
        } else {
            None
        }
    }
    pub(crate) fn selected_groups(&self) -> &BTreeSet<usize> {
        &self.groups
    }
    /// 粘贴和全选先解除旧拖动，随后再设置同一次选择中的节点和分线点。
    pub(crate) fn select_groups(&mut self, groups: std::ops::Range<usize>) {
        self.cancel_drag();
        self.groups.extend(groups);
    }
    pub fn clear_group(&mut self) {
        self.groups.clear();
    }
    pub(crate) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// 后台收到布局时，保护尚未松手提交的框。
    pub fn drawing_box(&self) -> bool {
        matches!(self.drag, Some(Drag::Box(_)))
    }
    /// 撤销可能移除正在拖动的节点，不能在恢复的文档中继续使用旧下标。
    pub fn cancel_drag(&mut self) {
        self.suspend();
        self.focus_node = None;
        self.points.clear();
        self.clear_group();
        self.selected.clear();
    }
    /// 保留当前指针捕获，不能调用会中断拖动的 cancel_drag。
    pub(crate) fn select_clone(&mut self, index: usize) {
        self.clear_group();
        self.points.clear();
        self.selected = vec![index];
        if let Some(Drag::CloneNode { copy, .. }) = &mut self.drag {
            *copy = Some(index);
        }
    }

    /// 连线在松手时才写入文档。Esc 仅丢弃当前拖线，保留节点选区、相机和编辑状态。
    /// 通用 cancel_drag 还会清空选区，不能用于此处。
    pub(crate) fn cancel_wire(&mut self) -> bool {
        if matches!(self.drag, Some(Drag::Wire(..))) {
            self.edge_pan.reset();
            self.drag = None;
            true
        } else {
            false
        }
    }

    /// Esc 优先撤销尚未提交的数值手势，不应退出子图或清空选区。
    pub(crate) fn cancel_number(&mut self) -> bool {
        if matches!(self.drag, Some(Drag::Number { .. } | Drag::Lora(_))) {
            self.drag = None;
            true
        } else {
            false
        }
    }

    /// 切走时只结束瞬时操作。已有选区、子图视口、分线点与便签滚动位置留在当前页。
    pub(crate) fn suspend(&mut self) {
        self.viewport = Rect::NOTHING;
        self.pending_link = None;
        self.middle_press = None;
        self.navigation = Default::default();
        self.camera = Default::default();
        self.edge_pan.reset();
        self.drag = None;
        self.group_motion = None;
        self.group_press_ctrl = false;
        self.press_modifiers = egui::Modifiers::NONE;
        self.break_press = None;
        self.editing = None;
        self.fields.clear();
        self.hover_media = None;
        self.menu_node = None;
        self.triggers.close();
        self.menu_segment = None;
        self.menu_link = None;
        self.rename_link = None;
        self.wires = None;
        self.note_areas.clear();
        self.note_link = None;
    }
    fn screen(&self, p: Pos2) -> Pos2 {
        p * self.zoom + self.offset
    }
    pub fn world(&self, p: Pos2) -> Pos2 {
        (p - self.offset) / self.zoom
    }
    fn zoom_at(&mut self, p: Pos2, scale: f32) {
        let before = self.world(p);
        // 小地图可将视图放大至 10 倍，切回主图时滚轮不能突然跳回较低上限。
        self.camera = Default::default();
        self.zoom = (self.zoom * scale).clamp(0.005, 10.);
        self.offset += p - self.screen(before);
    }
    fn rect(&self, r: Rect) -> Rect {
        Rect::from_min_max(self.screen(r.min), self.screen(r.max))
    }
    fn fit_all(&mut self, extent: Rect, r: Rect) {
        self.camera = Default::default();
        self.zoom = ((r.width() - 86.) / extent.width())
            .min((r.height() - 92.) / extent.height())
            .clamp(0.005, 1.35);
        self.offset = r.center() - extent.center() * self.zoom;
        self.fit = false;
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        g: &V,
        layout: &Geometry,
        (catalog, can_submit): (&V, bool),
        gallery: &crate::gallery::Gallery,
        (active, progress): (&str, f32),
    ) -> Vec<Action> {
        let (r, res) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.center = r.center();
        self.viewport = r;
        self.fields.clear();
        #[cfg(all(windows, feature = "metrics"))]
        self.source_badges.clear();
        let p = ui.painter_at(r);
        let nodes = list(&g["nodes"]);
        let mut actions = vec![];
        if let Some(t) = self.probe {
            self.fit_all(layout.extent, r);
            self.zoom_at(r.center(), 1. + 0.22 * (1. - (t * 1.7).cos()));
            self.offset += vec2(90. * t.sin(), 45. * (t * 2.).sin());
        } else if let Some(rect) = self.focus_node.take().and_then(|i| layout.rects.get(i)) {
            self.fit_all(*rect, r);
        } else if self.fit {
            self.fit_all(layout.extent, r);
        } else {
            self.move_camera(ui.ctx(), layout, g, r);
        }
        let pos = res
            .interact_pointer_pos()
            .or_else(|| ui.input(|i| i.pointer.hover_pos()))
            .unwrap_or(r.center());
        // 标签按原始滚轮事件调强度，不能把 egui 后续数帧的平滑余量再用于画布缩放。
        let can_scroll = res.hovered() && !self.editing.is_some_and(|rect| rect.contains(pos));
        self.triggers.begin();
        let zooming = self.drag_zoom(&res, pos);
        let hand = zooming || Self::hand_mode(ui.ctx());
        // 手形模式下滚轮只控制相机，不能意外改变 LoRA 权重或滚动下层控件。
        if !zooming
            && can_scroll
            && (hand || !self.trigger_wheel(ui, &p, nodes, layout, pos, &mut actions))
        {
            let d = ui.input(|i| i.smooth_scroll_delta().y);
            if !hand
                && d != 0.
                && !ui.input(|i| i.modifiers.command)
                && let Some(&(i, _)) = self
                    .note_areas
                    .iter()
                    .rev()
                    .find(|(_, area)| area.contains(pos))
                && layout
                    .rects
                    .iter()
                    .rposition(|&rect| self.rect(rect).contains(pos))
                    == Some(i)
                && layout.notes.contains_key(&i)
            {
                // 只截获可滚动便签上的滚轮。重叠时以最上层节点为准。
                *self.note_scroll.entry(key(&nodes[i]["id"])).or_default() -= d / self.zoom;
                ui.ctx().request_repaint();
            } else {
                self.wheel_input(ui.ctx(), pos, r);
            }
        }
        let z = self.zoom;
        // 与 label 的 5 点下限一致。此时标题和控件文字均不可见，
        // 只合并装饰性笔划，节点几何、端口和连线的命中位置不变。
        let overview = 14. * z < 5.;

        let snap = Grid::active(ui.ctx(), ui.input(|i| i.modifiers.shift));
        // 低倍率时只显示每隔 2 的幂个交点，仍与吸附网格共用原点。
        let base = snap.unwrap_or(32.) * z;
        let spacing = base * 2f32.powf((17. / base).log2().ceil().max(0.));
        // 对照测试在独立上下文中重放旧版逐点路径，发行版无需读取临时数据。
        #[cfg(test)]
        let batch = !ui.ctx().data(|d| {
            d.get_temp::<bool>(egui::Id::unique("reference_grid"))
                .unwrap_or(false)
        });
        #[cfg(not(test))]
        let batch = true;
        if !self.transparent {
            p.rect_filled(r, 0, BG);
            grid(&p, r, self.offset, spacing, batch);
        }
        let mut groups = vec![];
        for (idx, group) in list(&g["groups"]).iter().enumerate() {
            let b = &group["bounding"];
            let rect = self.rect(Rect::from_min_size(
                pos2(num(&b[0]), num(&b[1])),
                vec2(num(&b[2]), num(&b[3])),
            ));
            if !rect.is_positive() || !r.intersects(rect) {
                continue;
            }
            let size = group["font_size"]
                .as_f64()
                .map_or(20., |n| n.clamp(16., 50.) as f32);
            let header =
                Rect::from_min_size(rect.min, vec2(rect.width(), (30. * z).min(rect.height())));
            if list(b).len() >= 4 {
                groups.push((idx, header, rect));
            }
            // 原版分组标题与整框各叠加一次 25% 色层。标题命中区固定为
            // 30 个世界单位，与字体大小无关。保留旧工作流显式设置的字号。
            let fill = color(text(&group["color"]), C::from_rgb(51, 51, 85));
            p.rect_filled(rect, 0, fill.gamma_multiply(0.25));
            p.rect_filled(header, 0, fill.gamma_multiply(0.25));
            let stroke = if self.selected_groups().contains(&idx) {
                (2., BLUE)
            } else {
                (1., fill)
            };
            p.rect_stroke(rect, 0, stroke, StrokeKind::Inside);
            if !pinned(group) && group["locked"] != true {
                let d = (10. * z).min(rect.width()).min(rect.height());
                p.add(egui::Shape::convex_polygon(
                    vec![rect.max, rect.max - vec2(d, 0.), rect.max - vec2(0., d)],
                    fill,
                    egui::Stroke::NONE,
                ));
            }
            if pinned(group) {
                pin_icon(&p, header.left_top() + vec2(16., 18.) * z, z);
            }
            label(
                &p.with_clip_rect(r.intersect(rect)),
                rect.min + vec2(if pinned(group) { 30. } else { 10. }, 16.) * z,
                text(&group["title"]),
                size * z,
                colors::group_title(fill),
                false,
            );
        }
        let rects: Vec<_> = layout.rects.iter().map(|&r| self.rect(r)).collect();
        let mut ports: Vec<_> = layout
            .ports
            .iter()
            .map(|port| Port {
                at: self.screen(port.at),
                ..*port
            })
            .collect();
        // 子图边界是虚拟节点，不加入 nodes，避免保存时污染文档。
        let mut boundaries = vec![];
        for (out, name, ports_name) in [
            (true, "inputNode", "inputs"),
            (false, "outputNode", "outputs"),
        ] {
            let Some(world) = boundary_rect(g, name) else {
                continue;
            };
            let rect = self.rect(world);
            boundaries.push((name, rect));
            p.rect_filled(rect, 5, C::from_rgb(39, 43, 53));
            p.rect_stroke(rect, 5, (1., C::from_gray(84)), StrokeKind::Inside);
            label(
                &p,
                rect.min + vec2(9., 13.) * z,
                if out { "子图输入" } else { "子图输出" },
                13. * z,
                BLUE,
                false,
            );
            let clipped = p.with_clip_rect(rect.intersect(r));
            // 加号在现有端口之后，使用 len 作为仅存在于命中表中的追加位置，
            // 绝不把它写入节点或序列化为悬空连线。
            let count = list(&g[ports_name]).len();
            let at = pos2(
                if out { rect.right() } else { rect.left() },
                rect.top() + (36. + 22. * count as f32) * z,
            );
            ports.push(Port {
                idx: None,
                slot: count,
                out,
                at,
            });
            p.circle_stroke(at, 6. * z, (1., BLUE));
            for d in [vec2(3., 0.), vec2(0., 3.)] {
                p.line_segment([at - d * z, at + d * z], (1., BLUE));
            }
            label(
                &clipped,
                at + vec2(if out { -12. } else { 12. }, 0.) * z,
                if out { "新增输入" } else { "新增输出" },
                11. * z,
                DIM,
                out,
            );
            for (i, port) in list(&g[ports_name]).iter().enumerate() {
                let at = pos2(
                    if out { rect.right() } else { rect.left() },
                    rect.top() + (36. + 22. * i as f32) * z,
                );
                ports.push(Port {
                    idx: None,
                    slot: i,
                    out,
                    at,
                });

                p.circle_filled(at, 4. * z, wire(text(&port["type"])));
                label(
                    &clipped,
                    at + vec2(if out { -8. } else { 8. }, 0.) * z,
                    crate::subgraph::ports::display(port),
                    12. * z,
                    FG,
                    out,
                );
            }
        }
        // 移动端点时仅隐藏相应的首段或末段。共享路径仍由原有分线几何绘制。
        let style = links::Style::read(ui.ctx());
        // 原版的连线选区与节点选区互斥。下一次画布操作、切换页面、隐藏全图
        // 或文档变更都会结束这次选择。工具条由独立浮层接收输入。
        if !style.visible
            || (!zooming && (res.clicked() || res.secondary_clicked() || res.drag_started()))
            || !self.selected.is_empty()
            || !self.points.is_empty()
            || !self.groups.is_empty()
        {
            self.wires = None;
        }
        let marks = if style.visible {
            layout.links.marks.as_slice()
        } else {
            &[]
        };
        // 隐藏后不可直接操作旧圆点。整组拖动仍需携带组内的点，以免恢复时路径错位。
        if !style.visible {
            self.points.clear();
            self.menu_segment = None;
            self.menu_link = None;
        }
        let mut moving = vec![];
        let segments = if style.visible
            || self.pending_link.is_some()
            || matches!(self.drag, Some(Drag::Wire(..)))
        {
            layout.links.segments.as_slice()
        } else {
            &[]
        };
        let offset = self.offset;
        let hit = |at: Pos2| {
            // 原版折叠标题包含左、上边界，不含右、下边界。右侧出线点
            // 只显示已有连接，从点心起拖应平移画布，向内一格才移动节点。
            rects.iter().enumerate().rposition(|(idx, rect)| {
                rect.contains(at)
                    && (!collapsed(&nodes[idx]) || (at.x < rect.right() && at.y < rect.bottom()))
            })
        };
        let boundary = |at: Pos2| boundaries.iter().any(|(_, rect)| rect.contains(at));
        // 标签层在节点后方。绘制和两种鼠标操作共用世界坐标矩形。
        let (badges, reveal) = if style.visible && !layout.links.badges.is_empty() {
            let hover =
                (res.hovered() && hit(pos).is_none() && !boundary(pos)).then(|| self.world(pos));
            badges::prepare(&p, &layout.links.badges, g, hover)
        } else {
            Default::default()
        };
        // 新的图层只取代普通曲线，交互、预览悬停、折线和临时接线仍走原路径。
        let candidates = if style.visible && style.mode == crate::route_view::Mode::Spline {
            segments
        } else {
            &[]
        };
        let direct = if dense::paint(&p, self, candidates) {
            &[][..]
        } else {
            segments
        };
        // 弹窗期间延续原先的拖动预览，避免同时显示旧线和待选的新线。
        let pending = self.drag.or_else(|| {
            self.pending_link
                .map(|wire| Drag::Wire(wire.start, self.screen(wire.origin)))
        });
        for (index, seg) in direct.iter().enumerate() {
            if let Some(Drag::Wire(start, _)) = pending
                && let Some(at) = wiring::moving_anchor(start, g, seg)
            {
                moving.push(self.screen(at));
                continue;
            }
            if !style.visible {
                continue;
            }
            let (a, b) = (self.screen(seg.a), self.screen(seg.b));
            // 极长的反向连线即使两个端点都在视口外，控制点仍可能跨进视口。
            let highlighted = self.wires.as_ref().is_some_and(|w| w.highlights(index));
            let tint = if highlighted { C::WHITE } else { seg.color };
            let width = (3. * z).max(1.);
            if style.mode != crate::route_view::Mode::Spline {
                // 反向边的两端短线可能伸入视口。先保守裁剪，避免给不可见边分配点列。
                if Rect::from_two_pos(a, b)
                    .expand(15. * z + width)
                    .intersects(r)
                {
                    links::draw(&p, seg.polyline(style.mode, a, b, z), width, tint);
                }
            } else if seg.handles.is_some() {
                let mut spline = reveal.spline(seg, a, b, z, width);
                if highlighted {
                    spline.stroke = (width, tint).into();
                }
                if Rect::from_points(&spline.points)
                    .expand(width)
                    .intersects(r)
                {
                    spline::draw(&p, spline, width);
                }
            } else if Rect::from_two_pos(a, b)
                .expand2(crate::route_view::port_offset(a, b) + Vec2::splat(width))
                .intersects(r)
            {
                curve(&p, a, b, tint, width);
            }
        }
        use crate::route_view::{POINT_RADIUS, SLOT_OFFSET, SLOT_RADIUS, SlotState, slot_state};
        let radius = POINT_RADIUS * z;
        self.revealed = reveal
            .segments
            .first()
            .map(|s| (s.piece.edge, reveal.segments.len(), reveal.dots.len()));
        if !badges.is_empty() {
            badges::paint(&p, self, &layout.links.badges, &badges, style.mode, &reveal);
        }
        // 指针落点的遮挡决定能否操作，小圆环位于遮挡物之外的部分仍可用。
        // 从节点拖回来时只吸附中心圆点，拖动过程中原版不显示小圆环。
        let point_at = |pt: Pos2| {
            marks
                .iter()
                .filter(|m| (m.pos * z + offset).distance_sq(pt) <= radius * radius)
                .min_by_key(|m| m.document_order)
        };
        // 先按可见顺序确定唯一的手柄。直接落在隐藏手柄上的触摸用于平移，
        // 不允许穿透到下层分支。鼠标即使一帧内快速移入并按下也照常拾取。
        let allows_slot = self.navigation.slot_filter();
        let slot_at = |pt: Pos2| {
            marks
                .iter()
                .find_map(|m| {
                    let at = m.pos * z + offset;
                    m.handles()
                        .find(|start| {
                            slot_state((pt - at) / z, start.want_output()) == SlotState::Active
                        })
                        .map(|start| (start, at, m.id))
                })
                .and_then(|(start, center, id)| {
                    allows_slot(
                        pt,
                        touch::LitSlot {
                            id,
                            left: start.want_output(),
                            center,
                        },
                    )
                    .then_some((start, center))
                })
        };
        let hover_marks = !hand
            && !marks.is_empty()
            && res.hovered()
            && !ui.input(|i| i.pointer.any_down())
            && hit(pos).is_none()
            && !boundary(pos);
        // 与 slot_at 保持同一顺序。相向的两个手柄可能同时在热区内，
        // 最后只点亮会被拖动的那个，避免第二个圆环盖住第一枚高亮。
        let mut active_slot = None;
        let mut over_center = false;
        for m in marks {
            let at = self.screen(m.pos);
            if !r.expand((SLOT_OFFSET + SLOT_RADIUS + 1.) * z).contains(at) {
                continue;
            }
            // 未接通的点先盖住下层曲线，再以和悬空线相同的透明度着色。
            // 已接通点保持实色，内圆作浅色高光，拖动手柄仍使用端口原色。
            let opacity = if m.branches == 0 {
                p.circle_filled(at, radius, BG);
                0.33
            } else {
                1.
            };
            reroute_dot(&p, at, z, m.color, opacity);
            if self.points.contains(&m.id) {
                p.circle_stroke(at, radius * 1.2, (z, FG));
            }
            if !hover_marks {
                continue;
            }
            over_center |= pos.distance_sq(at) <= radius * radius;
            for start in m.handles() {
                let left = start.want_output();
                let state = slot_state((pos - at) / z, left);
                if state != SlotState::Hidden {
                    let tip = at + vec2(if left { -SLOT_OFFSET } else { SLOT_OFFSET }, 0.) * z;
                    if state == SlotState::Active && active_slot.is_none() {
                        active_slot = Some((
                            tip,
                            m.color,
                            touch::LitSlot {
                                id: m.id,
                                left,
                                center: at,
                            },
                        ));
                        continue;
                    }
                    let fill = C::from_rgba_unmultiplied(127, 127, 127, 77);
                    p.circle(tip, SLOT_RADIUS * z, fill, (z, C::from_black_alpha(128)));
                }
            }
        }
        // 另一枚圆心盖住热区时，按下只会移动该圆点。
        self.navigation.lit = if !over_center && let Some((tip, fill, slot)) = active_slot {
            p.circle(tip, SLOT_RADIUS * z, fill, (z, C::from_black_alpha(128)));
            Some(slot)
        } else {
            None
        };
        let mut hovered_update = None;
        let mut hovered_seed = None;
        let mut hovered_director = None;
        let mut hovered_rg = None;
        self.note_areas.clear();
        let mut hovered_link = None;
        let mut hovered_widget = None;
        // 快速拖动的第一帧指针可能已经跨过其他行，必须按按下位置命中。
        let at = if res.drag_started() {
            ui.input(|i| i.pointer.press_origin()).unwrap_or(pos)
        } else {
            pos
        };
        let mut box_hit = None;
        let mut number_hit = None;
        let mut choice_hit = None;
        let numeric_drag = if let Some(Drag::Number {
            index,
            slot,
            rule,
            motion,
        }) = &mut self.drag
            && let Some(&rect) = rects.get(*index)
        {
            motion.advance(ui, rect, z, pos);
            Some((*index, *slot, *rule, motion.steps()))
        } else {
            None
        };
        let mut upstream = None;
        let mut clipped_value = None;
        let mut hovered_lora = None;
        let mut hovered_weight = None;
        let mut lora_hit = None;
        let mut all_loras = None;
        let mut hovered_trigger = None;
        let mut tag_hit = None;
        let mut hovered_image = None;
        let mut compare_areas = Vec::new();
        self.hover_media = None;
        let mut hovered_input = None;
        // 缩略视图里，纯色直角矩形无需逐个生成羽化轮廓。与普通矩形一样对齐物理
        // 像素，碰到一个带预览或选中的完整节点时先提交前一批，保持重叠次序。
        let mut blocks = egui::Mesh::default();
        let ppp = ui.ctx().pixels_per_point();
        let align = |v: Pos2| pos2((v.x * ppp).round() / ppp, (v.y * ppp).round() / ppp);
        let flush = |mesh: &mut egui::Mesh| {
            if !mesh.indices.is_empty() {
                p.add(egui::Shape::mesh(std::mem::take(mesh)));
            }
        };
        // 布局按节点顺序追加端口。画完一个节点就提交它的端口和标签，
        // 让后绘制的节点按同一层次遮挡它们。单游标顺序扫描，避免每个节点遍历全部端口。
        let mut next_port = 0;
        let mut draw_ports = |idx: usize, blocks: &mut egui::Mesh| {
            while let Some(port) = ports.get(next_port).filter(|p| p.idx == Some(idx)) {
                next_port += 1;
                if !r.contains(port.at) {
                    continue;
                }
                let n = &nodes[idx];
                let info = &n[if port.out { "outputs" } else { "inputs" }][port.slot];
                let c = if n["type"] == legacy::CLASS {
                    layout.route_colors.get(&idx).copied()
                } else {
                    None
                }
                .unwrap_or_else(|| wire(text(&info["type"])));
                if overview {
                    let size = Vec2::splat(((8. * z).max(1.) * ppp).round().max(1.) / ppp);
                    blocks.add_colored_rect(
                        Rect::from_min_size(align(port.at - size * 0.5), size),
                        c,
                    );
                    continue;
                }
                // 列表端口采用原版九宫格，端口中心和点击半径不随形状改变。
                // 缩到每格不足一个物理像素时回退为实心方块，避免格线闪烁。
                if info["shape"] == 6
                    || (port.out
                        && info["shape"].is_null()
                        && catalog[text(&n["type"])]["output_is_list"][port.slot] == true)
                {
                    let size = Vec2::splat(10. * z);
                    if z * ppp < 0.55 {
                        p.rect_filled(Rect::from_center_size(port.at, size), 0, c);
                    } else {
                        p.rect_filled(Rect::from_center_size(port.at, size), 0, BG);
                        for x in -1..=1 {
                            for y in -1..=1 {
                                let center = port.at + vec2(x as f32, y as f32) * 3.55 * z;
                                p.rect_filled(
                                    Rect::from_center_size(center, Vec2::splat(2.65 * z)),
                                    0,
                                    c,
                                );
                            }
                        }
                    }
                } else {
                    p.circle_filled(port.at, 5.7 * z, BG);
                    p.circle_filled(port.at, 4.4 * z, c);
                }
                if !port.out
                    && layout
                        .failures
                        .get(&idx)
                        .is_some_and(|fields| fields.contains(text(&info["name"])))
                {
                    p.circle_stroke(port.at, 7.2 * z, (2., FAILURE));
                }
                if !collapsed(n) && !info["widget"].is_object() {
                    let name = info["label"].as_str().unwrap_or(text(&info["name"]));
                    let clip = p.with_clip_rect(rects[idx].intersect(r));
                    let mut at = port.at + vec2(if port.out { -10. } else { 10. }, 0.) * z;
                    // VHS 用彩色方块区分源信息和加载后信息。中文字库可能缺少这些 emoji，
                    // 仅在画布上补画对应色块，API 与工作流仍保留原端口名称。
                    let mut shown = name;
                    if port.out && text(&n["type"]).starts_with("VHS_VideoInfo") && z >= 0.42 {
                        for (tag, color) in [
                            ('🟦', C::from_rgb(73, 151, 237)),
                            ('🟨', C::from_rgb(242, 194, 55)),
                            ('🟩', C::from_rgb(98, 186, 85)),
                        ] {
                            if let Some(base) = name.strip_suffix(tag) {
                                shown = base;
                                clip.rect_filled(
                                    Rect::from_center_size(
                                        at - vec2(4., 0.) * z,
                                        Vec2::splat(8. * z),
                                    ),
                                    1,
                                    color,
                                );
                                at.x -= 12. * z;
                                break;
                            }
                        }
                    }
                    label(&clip, at, shown, 12. * z, FG, port.out);
                }
            }
        };
        for (idx, n) in nodes.iter().enumerate() {
            let rect = rects[idx];
            if !r.intersects(rect) {
                draw_ports(idx, &mut blocks);
                continue;
            }
            let (header, body, unknown) = layout.styles[idx];
            if !collapsed(n) && (n["type"] == "Reroute" || rg_route::compact(n, catalog)) {
                flush(&mut blocks);
                p.rect_filled(rect, (rect.height() * 0.5) as u8, body);
                if pinned(n) {
                    pin_icon(&p, rect.center(), z);
                }
                let stroke = if self.selected.contains(&idx) {
                    (2., BLUE)
                } else {
                    (1., header)
                };
                p.rect_stroke(
                    rect,
                    (rect.height() * 0.5) as u8,
                    stroke,
                    StrokeKind::Inside,
                );
                draw_ports(idx, &mut blocks);
                continue;
            }
            let effective_mode = layout
                .switches
                .mode(n, || self.output_key(n).unwrap_or_default());
            let running = self.running(n, active);
            let failed = layout.failures.get(&idx);
            let detailed = failed.is_some()
                || !overview
                || self.selected.contains(&idx)
                || running
                || layout.exposed.contains_key(&idx)
                || (!gallery.nodes.is_empty()
                    && self
                        .preview_key(n)
                        .is_some_and(|id| gallery.nodes.contains_key(&id)));
            if !detailed {
                let muted = matches!(effective_mode, 2 | 4);
                let body = if muted {
                    body.gamma_multiply(0.52)
                } else {
                    body
                };
                let header = if effective_mode == 4 {
                    C::from_rgb(105, 75, 137)
                } else {
                    header
                };
                let snapped = Rect::from_min_max(align(rect.min), align(rect.max));
                if snapped.is_positive() {
                    blocks.add_colored_rect(snapped, body);
                    let bottom = align(rect.right_top() + vec2(0., 30. * z))
                        .y
                        .max(snapped.top() + 1. / ppp)
                        .min(snapped.bottom());
                    blocks.add_colored_rect(
                        Rect::from_min_max(snapped.min, pos2(snapped.right(), bottom)),
                        header,
                    );
                }
                draw_ports(idx, &mut blocks);
                continue;
            }
            flush(&mut blocks);
            let id = self.preview_key(n);
            let meta = crate::controls::editor_meta(n, catalog);
            let radius = 8. * z;
            p.rect_filled(
                rect.translate(vec2(2., 4.) * z),
                radius,
                C::from_black_alpha(80),
            );
            p.rect_filled(rect, radius, body);
            let head = Rect::from_min_size(rect.min, vec2(rect.width(), 30. * z));
            // 半透明标题不能再用同色矩形补下半部，否则中间会有深浅分界。
            let mut corners = egui::CornerRadius::from(radius);
            if !collapsed(n) {
                corners.sw = 0;
                corners.se = 0;
            }
            p.rect_filled(head, corners, header);
            let clip = p.with_clip_rect(rect.intersect(r));
            let line = if failed.is_some() {
                FAILURE
            } else if running {
                C::LIGHT_GREEN
            } else if self.selected.contains(&idx) {
                BLUE
            } else if unknown {
                C::from_rgb(236, 105, 107)
            } else if effective_mode == 4 {
                C::from_rgb(188, 118, 234)
            } else {
                C::from_gray(75)
            };
            p.rect_stroke(
                rect,
                radius,
                (
                    if failed.is_some() {
                        3.
                    } else if unknown || self.selected.contains(&idx) {
                        2.
                    } else {
                        1.
                    },
                    line,
                ),
                StrokeKind::Inside,
            );
            let start = rect.left_top();
            if pinned(n) {
                pin_icon(&clip, start + vec2(15., 15.) * z, z);
            } else {
                clip.circle_filled(
                    start + vec2(15., 15.) * z,
                    5. * z,
                    if collapsed(n) {
                        FG
                    } else {
                        C::from_black_alpha(135)
                    },
                );
            }
            // 状态放在标题右侧，折叠后和被选中时仍然可辨。裁掉超长标题以免重叠。
            let mode = match effective_mode {
                _ if failed.is_some() => Some(("错误", "错", FAILURE)),
                2 => Some(("禁用", "禁", C::from_rgb(251, 171, 166))),
                4 => Some(("旁路", "旁", C::from_rgb(221, 180, 255))),
                _ => None,
            };
            // 采样进度归属于当前执行路径。仅在标题内部绘制，折叠或改变
            // 进度均不触发布局变化，连线、端口和点击热区保持原位。
            let mut title_area = head;
            if running && progress.is_finite() && progress > 0. {
                let value = progress.min(1.);
                let mut bar = Rect::from_min_max(
                    head.left_bottom() + vec2(8., -4.) * z,
                    head.right_bottom() - vec2(8., 1.) * z,
                );
                if bar.is_positive() {
                    clip.rect_filled(bar, 0, C::from_black_alpha(155));
                    bar.max.x = bar.left() + bar.width() * value;
                    clip.rect_filled(bar, 0, EXECUTION_FILL);
                }
                if mode.is_none() && !collapsed(n) && head.width() >= 110. * z && z >= 0.55 {
                    title_area.max.x -= 56. * z;
                    let badge = Rect::from_center_size(
                        head.right_center() - vec2(29., 1.) * z,
                        vec2(44., 18.) * z,
                    );
                    clip.rect_filled(badge, 4. * z, C::from_black_alpha(175));
                    clip.text(
                        badge.center(),
                        Align2::CENTER_CENTER,
                        format!("{:.0}%", value * 100.),
                        zoom_font(12. * z, clip.pixels_per_point()),
                        EXECUTION_FILL,
                    );
                }
            }
            if let Some((name, short, color)) = mode {
                // 折叠时两端余量固定，用一个字保留状态，避免徽章盖住整个短标题。
                let (name, width) = if collapsed(n) {
                    (short, 20.)
                } else {
                    (name, 36.)
                };
                let badge = Rect::from_center_size(
                    head.right_center() - vec2(8. + width * 0.5, 0.) * z,
                    vec2(width, 19.) * z,
                );
                clip.rect_filled(badge, 4. * z, C::from_black_alpha(145));
                label(
                    &clip,
                    badge.left_center() + vec2(if collapsed(n) { 4. } else { 6. }, 0.) * z,
                    name,
                    12. * z,
                    color,
                    false,
                );
                title_area.max.x = badge.left() - 4. * z;
            }
            label(
                &clip.with_clip_rect(title_area),
                start + vec2(28., 15.) * z,
                layout
                    .instance_titles
                    .get(&idx)
                    .map_or_else(|| title(n, meta), String::as_str),
                if collapsed(n) && mode.is_some() {
                    12. * z
                } else {
                    14. * z
                },
                FG,
                false,
            );
            if collapsed(n) {
                draw_ports(idx, &mut blocks);
                continue;
            }
            let inputs = list(&n["inputs"]);
            let outputs = list(&n["outputs"]);
            let keys = &layout.widget_names[idx];
            let effective = prompt::effective_values(n, meta, keys);
            let values = effective.as_ref();
            let offset = inputs
                .iter()
                .filter(|i| !i["widget"].is_object())
                .count()
                .max(outputs.len());
            // 字典还可能包含预览元数据；实际可见控件由与 API 相同的键表决定。
            let multi = crate::kj::multi(text(&n["type"]));
            let easy = crate::controls::easy(n);
            let manual = easy && !crate::controls::linked(n);
            let rg = crate::rgseed::known(n);
            let slots = if multi || easy || rg || crate::impact::weilin(n) || values.is_object() {
                keys.len()
            } else {
                list(values).len()
            };
            let first_key = keys.first().map(String::as_str).unwrap_or("");
            let first_value = if values.is_object() {
                &values[first_key]
            } else {
                &values[0]
            };
            let linked = |k: &str| {
                inputs.iter().any(|port| {
                    !port["link"].is_null() && (port["widget"]["name"] == k || port["name"] == k)
                })
            };
            let multiline = slots == 1
                && first_value.is_string()
                && (matches!(
                    text(&n["type"]),
                    "CLIPTextEncode" | "Note" | "MarkdownNote" | "PrimitiveStringMultiline"
                ) || layout.instance_text.contains(&idx) && !layout.exposed.contains_key(&idx))
                && (matches!(
                    text(&n["type"]),
                    "CLIPTextEncode" | "PrimitiveStringMultiline"
                ) || rect.height() > (80. + 22. * offset as f32) * z);
            let result_text = id.as_ref().and_then(|k| gallery.text.get(k));
            // LiteGraph 有时把上传按钮序列化成数组末尾的 "image"。
            // 它不是可编辑参数，也不能在新工作流中再重复占一行。
            let media = crate::upload::media_field(text(&n["type"])).is_some();
            let load = n["type"] == "LoadImage" || media;
            let loader = extensions::lora_list(text(&n["type"]));
            let prompts = n["type"] == extensions::PROMPTS;
            let split = n["type"] == "TextToList";
            let rows = if loader || prompts || split || n["type"] == extensions::SHOW {
                0
            } else if load
                && values.is_array()
                && (values[1] == "image" || media && n["type"] != "VHS_LoadVideo")
            {
                1
            } else if multiline
                || result_text.is_some()
                    && matches!(text(&n["type"]), "PreviewAny" | "ShowText|pysssss")
            {
                0
            } else {
                slots
            };
            // 隐藏参数仍占用序列化索引 j，绘制与按钮位置只计算可见行。
            let director = layout.directors.get(&idx);
            let board = layout.boards.get(&idx);
            let moss = layout.moss.get(&idx);
            let mut visible = 0;
            for j in 0..rows {
                let k = keys.get(j).map(String::as_str).unwrap_or("");
                if extensions::hidden(k)
                    || (k == "branch_names" && crate::graph::branch::active(n))
                    || (crate::boxes::known(n) && matches!(k, "editor_state" | "last_incoming"))
                    || prompt::spec(meta, k)[1]["hidden"] == true
                    || director.is_some()
                        && (crate::director::internal(k)
                            || k == "timeline_data"
                            || k == "total_frames")
                    || board.is_some()
                        && (crate::board::internal(k)
                            || (k != "random_mode"
                                && crate::board::draw::requested(n)
                                && crate::board::draw::inactive_field(k)))
                    || crate::impact::hidden(n, k)
                    || crate::filename::hidden(n, keys, k)
                    || moss.is_some_and(|v| v.hidden(n, k))
                {
                    continue;
                }
                let line = visible;
                visible += 1;
                let v = if values.is_object() {
                    &values[k]
                } else {
                    &values[j]
                };
                let form = layout.forms.get(&idx).and_then(|f| f.rows.get(j));
                let y = form.map_or(
                    layout.widget_rows[idx].y(line)
                        + if j > 2 && moss.is_some() {
                            crate::moss::CHART
                        } else {
                            0.
                        },
                    |f| f.y,
                );
                if y * z > rect.height() {
                    break;
                }
                let row = Rect::from_min_size(
                    start + vec2(14., y - 9.) * z,
                    vec2(rect.width() - 28. * z, form.map_or(19., |f| f.height) * z),
                );
                // 在控件之外绘制轮廓，不参与布局或鼠标命中。隐藏输入仍可从错误菜单查看。
                if failed.is_some_and(|fields| fields.contains(k)) && row.is_positive() {
                    clip.rect_stroke(row, 4., (1.5, FAILURE), StrokeKind::Outside);
                }
                // random_mode 有自己的输入端口。保留这一行，避免数量和种子错位；
                // 只画模式状态，不注册控件点击，关闭抽取需走属性里的完整事务。
                if board.is_some() && k == "random_mode" && crate::board::draw::requested(n) {
                    clip.rect_filled(row, 6. * z, C::from_rgb(27, 65, 66));
                    label(
                        &clip,
                        row.left_center() + vec2(9. * z, 0.),
                        "random_mode",
                        12. * z,
                        FG,
                        false,
                    );
                    label(
                        &clip,
                        row.right_center() - vec2(9. * z, 0.),
                        "列表抽取",
                        12. * z,
                        C::from_rgb(115, 226, 197),
                        true,
                    );
                    continue;
                }
                if j == 0
                    && let Some(field) = crate::video_edit::field(n)
                {
                    let hot = !linked(field) && res.hovered() && row.contains(pos);
                    if hot {
                        hovered_widget = Some((idx, j));
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    clip.rect_filled(
                        row,
                        5.,
                        if hot {
                            C::from_rgb(46, 76, 103)
                        } else {
                            C::from_rgb(30, 46, 65)
                        },
                    );
                    if z > 0.4 {
                        let body = clip.with_clip_rect(clip.clip_rect().intersect(row));
                        let tag = if field == "trim" { "剪辑" } else { "裁剪" };
                        label(
                            &body,
                            row.left_center() + vec2(8. * z, 0.),
                            tag,
                            12. * z,
                            BLUE,
                            false,
                        );
                        let summary = if linked(field) {
                            "来自上游".to_string()
                        } else {
                            crate::video_edit::summary(n, field)
                        };
                        label(
                            &body,
                            row.right_center() - vec2(8. * z, 0.),
                            &summary,
                            12. * z,
                            FG,
                            true,
                        );
                    }
                    continue;
                }
                if form.is_some_and(|f| f.height > 19.) {
                    let driven = linked(k);
                    let hot = !driven && row.contains(pos) && res.hovered();
                    if hot {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                        hovered_widget = Some((idx, j));
                    }
                    clip.rect_filled(
                        row,
                        4,
                        if hot {
                            C::from_rgb(36, 48, 66)
                        } else {
                            C::from_rgb(26, 28, 34)
                        },
                    );
                    if z > 0.4 {
                        let body = clip.with_clip_rect(row.intersect(clip.clip_rect()));
                        let title = crate::multiline::title(text(&n["type"]), k);
                        let title = if title.is_empty() {
                            layout
                                .aliases
                                .get(text(&n["type"]))
                                .and_then(|map| map.get(k))
                                .map_or(k, String::as_str)
                        } else {
                            title
                        };
                        // 接线后只读取上游值，本地草稿即使有语法问题也不影响该输入。
                        let hint = form.filter(|_| !driven).and_then(|row| row.hint.as_deref());
                        label(
                            &body,
                            row.min + vec2(7., 10.) * z,
                            hint.unwrap_or(title),
                            11.5 * z,
                            if hint.is_some() {
                                C::from_rgb(255, 181, 103)
                            } else {
                                BLUE
                            },
                            false,
                        );
                        // 最小 50 单位的 customtext 还要扣除行距和标题。紧凑时
                        // 缩短标签下的空隙，确保原倍率仍有至少 24 单位可用于行内编辑。
                        let inset = if row.height() < 49. * z { 18. } else { 21. };
                        let field = Rect::from_min_max(
                            row.min + vec2(7., inset) * z,
                            row.max - vec2(7., 3.) * z,
                        );
                        let font = (13. * z).round();
                        if driven {
                            preview(&body, field, "来自上游 · 断开后使用本地文本", font, DIM, 48);
                        } else if field.is_positive() {
                            self.fields.push(TextField {
                                structured: crate::multiline::structured(k),
                                node: idx,
                                slot: j,
                                rect: field,
                                font,
                            });
                            if self.editing != Some(field) {
                                preview(&body, field, text(v), font, FG, 960);
                            }
                        }
                    }
                    continue;
                }
                clip.rect_filled(row, 9. * z, C::from_rgb(26, 28, 34));
                if n["type"] == extensions::TRIGGER && k == "toggle_trigger_words" {
                    let hot = row.contains(pos) && res.hovered();
                    let sync = pos.x > row.right() - 62. * z;
                    let count = list(v).len();
                    label(
                        &clip,
                        row.left_center() + vec2(9. * z, 0.),
                        &format!("编辑触发词 · {count}"),
                        12. * z,
                        FG,
                        false,
                    );
                    label(
                        &clip,
                        row.right_center() - vec2(8. * z, 0.),
                        "同步",
                        12. * z,
                        BLUE,
                        true,
                    );
                    if hot && sync {
                        hovered_trigger = Some(idx);
                    } else if hot {
                        hovered_widget = Some((idx, j));
                    }
                    continue;
                }
                // 已连线控件的序列化值只是断线后恢复的默认值。共享定义可能对应
                // 多个不同的实例参数，不能把模板值当成当前运行值显示。
                let linked = linked(k);
                if !linked && row.contains(pos) && res.hovered() {
                    hovered_widget = Some((idx, j));
                    clip.rect_stroke(row, 9. * z, (1., BLUE), StrokeKind::Inside);
                }
                let name = inputs
                    .iter()
                    .find(|p| p["widget"]["name"] == k)
                    .and_then(|p| p["label"].as_str())
                    .or_else(|| {
                        layout
                            .aliases
                            .get(text(&n["type"]))?
                            .get(k)
                            .map(String::as_str)
                    })
                    .unwrap_or(k);
                let binding = linked.then(|| layout.bindings.get(&(idx, j))).flatten();
                let mut s = if let Some(b) = binding {
                    b.label.clone()
                } else if linked {
                    "来自上游".to_owned()
                } else if let Some(s) = v.as_str() {
                    s.chars().take(128).take_while(|&c| c != '\n').collect()
                } else if let Some(arr) = v.as_array() {
                    format!("[{} 项]", arr.len())
                } else if v.is_object() {
                    "{…}".to_owned()
                } else {
                    key(v)
                };
                if j == 2
                    && let Some(view) = moss
                {
                    let chart = Rect::from_min_size(
                        row.left_bottom() + vec2(0., 3.) * z,
                        vec2(row.width(), (crate::moss::CHART - 6.) * z),
                    );
                    view.chart(&clip, chart, z);
                    if !linked {
                        s = if view.linked {
                            "本地权重 · 查看摘要".into()
                        } else {
                            "SFT 权重 · L00 – L41".into()
                        };
                        if chart.contains(pos) && res.hovered() {
                            hovered_widget = Some((idx, j));
                            let inner = chart.shrink(7. * z);
                            let layer =
                                (((pos.x - inner.left()) / inner.width() * 42.) as usize).min(41);
                            s = format!("L{layer:02}   {:.2}%", view.weights[6 + layer] * 100.);
                        }
                    }
                }
                let swatch = if !linked
                    && k == "color"
                    && let Some(c) = v.as_u64()
                {
                    s = format!("#{c:06X}");
                    Some(C::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8))
                } else {
                    None
                };
                // 详细视图的数值行在文字消失前后都能拖动。保留低倍率下的单击
                // 弹窗和概览模式，避免在未画出控件时修改看不见的参数。
                let numeric_scale =
                    z >= 0.42 || (!overview && (res.drag_started() || numeric_drag.is_some()));
                let rule = if !linked && numeric_scale && row.width() > 105. * z && v.is_number() {
                    layout.numbers.get(&(idx, j)).copied()
                } else {
                    None
                };
                if let Some((i, slot, preview, delta)) = numeric_drag
                    && i == idx
                    && slot == j
                    && rule == Some(preview)
                    && let Some(next) = preview.adjust(delta)
                {
                    s = key(&next);
                    clip.rect_stroke(row, 9. * z, (1.5, BLUE), StrokeKind::Inside);
                }
                let shortened = !linked && v.as_str().is_some_and(|raw| raw.len() > s.len());
                let hover = row.contains(pos) && res.hovered();
                if hover && let Some(b) = binding {
                    upstream = Some((idx, b.source));
                    clip.rect_stroke(row, 9. * z, (1., BLUE), StrokeKind::Inside);
                    clipped_value = Some((idx, b.detail.clone()));
                }
                let hint = hover.then(|| {
                    let raw = if !linked {
                        v.as_str().unwrap_or(&s)
                    } else {
                        &s
                    };
                    // 只在悬停时构造提示，超长内容仍通过编辑器查看全文。
                    format!(
                        "{}\n{}",
                        name.chars().take(128).collect::<String>(),
                        raw.chars().take(512).collect::<String>()
                    )
                });
                // 开关保留文本真值，颜色和圆点位置同时区分状态。轨道仅在
                // 足够宽且未连线时显示，避免遮挡长参数或外部输入提示。
                let mut line_row = row;
                let choice = layout.choices.get(&(idx, j)).copied().filter(|_| !linked);
                let directions = rule.map(numbers::Rule::directions).or_else(|| {
                    choice
                        .filter(|_| z >= 0.42 && row.width() > 105. * z)
                        .map(|c| [-1, 1].map(|s| c.neighbor(s).is_some()))
                });
                if let Some(directions) = directions {
                    let side = if at.x < rect.left() + 40. * z {
                        -1
                    } else if at.x > rect.right() - 40. * z {
                        1
                    } else {
                        0
                    };
                    let hot = row.contains(at)
                        && rect.contains(at)
                        && (res.hovered() || res.drag_started());
                    if hot {
                        if let Some(rule) = rule {
                            number_hit = Some((idx, j, rule, side));
                        } else {
                            choice_hit = Some((idx, j, side));
                        }
                    }
                    numbers::arrows(&clip, row, z, directions, if hot { side } else { 0 });
                    line_row = line_row.shrink2(vec2(12. * z, 0.));
                }
                if row.width() > 105. * z
                    && z >= 0.42
                    && choice.is_none()
                    && crate::controls::toggleable(n, meta, k, v)
                {
                    let on = v == true;
                    let center = row.right_center() - vec2(19., 0.) * z;
                    let rail = Rect::from_center_size(center, vec2(24., 12.) * z);
                    clip.rect_filled(
                        rail,
                        (6. * z) as u8,
                        if on { BLUE } else { C::from_gray(78) },
                    );
                    clip.circle_filled(
                        center + vec2(if on { 6. } else { -6. }, 0.) * z,
                        4. * z,
                        FG,
                    );
                    line_row.max.x -= 29. * z;
                }
                let missing = choice.is_some_and(|c| c.index.is_none())
                    || !linked
                        && crate::multiline::stale(text(&n["type"]), k, prompt::spec(meta, k), v);
                if missing {
                    clip.rect_stroke(row, 9. * z, (1., C::LIGHT_YELLOW), StrokeKind::Inside);
                }
                let cropped = widget_line(&clip, line_row, z, name, s, swatch);
                if binding.is_none()
                    && (shortened || cropped || missing)
                    && let Some(hint) = hint
                {
                    clipped_value = Some((
                        idx,
                        if missing {
                            format!("当前后端没有此选项，请重新选择\n{hint}")
                        } else {
                            hint
                        },
                    ));
                }
            }
            if rg {
                let last = crate::rgseed::last(&gallery.seeds, g, n);
                for button in crate::rgseed::BUTTONS {
                    let rect = Rect::from_min_size(
                        start + vec2(14., 36. + 22. * (offset + visible) as f32) * z,
                        vec2((rect.width() - 28. * z).max(1.), 20. * z),
                    );
                    let enabled = button.enabled(n, last);
                    let hot = enabled && res.hovered() && rect.contains(pos);
                    clip.rect_filled(
                        rect,
                        5. * z,
                        if hot {
                            C::from_rgb(53, 93, 155)
                        } else {
                            C::from_rgb(64, 69, 83)
                        },
                    );
                    let body = clip.with_clip_rect(rect.intersect(clip.clip_rect()));
                    body.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        button.label(last),
                        zoom_font(12. * z, clip.pixels_per_point()),
                        if enabled { FG } else { DIM },
                    );
                    if hot {
                        hovered_rg = Some((idx, button));
                    }
                    visible += 1;
                }
            }
            if multi || manual {
                let online = can_submit && catalog[crate::controls::EASY].is_object();
                // 按钮没有可提交的值。无论文件是否带有末尾 null，都只显示一行。
                let button = Rect::from_min_size(
                    start + vec2(14., 36. + 22. * (offset + visible) as f32) * z,
                    vec2(rect.width() - 28. * z, 20. * z),
                );
                let hot = res.hovered() && button.contains(pos);
                clip.rect_filled(
                    button,
                    5. * z,
                    if hot {
                        C::from_rgb(53, 93, 155)
                    } else {
                        C::from_rgb(64, 69, 83)
                    },
                );
                clip.text(
                    button.center(),
                    Align2::CENTER_CENTER,
                    if manual {
                        crate::controls::button(online)
                    } else {
                        "更新输入端口"
                    },
                    zoom_font(12. * z, clip.pixels_per_point()),
                    FG,
                );
                if hot {
                    if manual {
                        hovered_seed = Some((idx, online));
                    } else {
                        hovered_update = Some(idx);
                    }
                }
                visible += 1;
            }
            let rows = visible;
            if let Some((message, warn)) =
                crate::batch_io::hint(text(&n["type"]), keys, values, inputs)
                    .or_else(|| crate::video_sr::hint(n, keys, values))
                    .or_else(|| crate::impact::hint(n))
                    .or_else(|| crate::loop_video::hint(n, keys, values))
                    .or_else(|| crate::h3::hint(n, keys, values))
            {
                // 多行表单按实际末行定位，固定行高的估算会把删除警告画进正文。
                let top = layout
                    .forms
                    .get(&idx)
                    .and_then(|f| f.rows.last())
                    .map_or(40. + 22. * (offset + rows) as f32, |r| {
                        r.y - 9. + r.height + 6.
                    });
                let bottom =
                    Rect::from_min_max(start + vec2(12., top) * z, rect.max - vec2(12., 3.) * z);
                if bottom.is_positive() {
                    let tint = if warn {
                        C::from_rgb(250, 190, 107)
                    } else {
                        DIM
                    };
                    label(
                        &clip.with_clip_rect(clip.clip_rect().intersect(bottom)),
                        bottom.left_top() + vec2(2., 10.) * z,
                        message,
                        12. * z,
                        tint,
                        false,
                    );
                }
            }
            if load {
                let width = (rect.width() - 33. * z) * 0.5;
                let labels = if media {
                    ["上传文件…", "播放预览"]
                } else {
                    ["上传图片…", "编辑遮罩…"]
                };
                for (i, label) in labels.iter().enumerate() {
                    let button = Rect::from_min_size(
                        start
                            + vec2(
                                14. * z + i as f32 * (width + 5. * z),
                                (layout.widget_rows[idx].y(rows) - 9.) * z,
                            ),
                        vec2(width, 19. * z),
                    );
                    let hot = res.hovered() && rect.contains(pos) && button.contains(pos);
                    clip.rect_filled(
                        button,
                        6. * z,
                        if hot {
                            C::from_rgb(53, 93, 155)
                        } else {
                            C::from_rgb(64, 69, 83)
                        },
                    );
                    if width > 55. * z && z > 0.4 {
                        clip.text(
                            button.center(),
                            Align2::CENTER_CENTER,
                            *label,
                            FontId::proportional((11.5 * z).round()),
                            FG,
                        );
                    }
                    if hot {
                        hovered_input = Some((idx, i));
                    }
                }
            }
            let top = layout.forms.get(&idx).map_or(
                layout.widget_rows[idx].y(rows + usize::from(load)) - 6.,
                |f| f.height,
            );
            let area = if n["type"] == extensions::TRIGGER {
                triggers::trigger_area(n, rect, z)
            } else {
                Rect::from_min_max(start + vec2(10., top) * z, rect.max - Vec2::splat(10. * z))
            };
            if (!layout.forms.contains_key(&idx) || layout.exposed.contains_key(&idx))
                && area.is_positive()
                && area.height() > 30. * z
            {
                if let Some(size) = crate::boxes::dimensions(n) {
                    // 从节点空白布局区起拖画框，从标题起拖仍移动节点。Shift 暂停网格吸附。
                    let inner = if area.height() > 65. * z && z > 0.4 {
                        clip.text(
                            area.center_top(),
                            Align2::CENTER_TOP,
                            format!("边界框 · {}    拖动画框，点击编辑", list(&values[2]).len()),
                            zoom_font(12. * z, clip.pixels_per_point()),
                            FG,
                        );
                        Rect::from_min_max(area.min + vec2(0., 20. * z), area.max)
                    } else {
                        area
                    };
                    let frame = crate::boxes::fit(inner, size);
                    let draft = match self.drag {
                        Some(Drag::Box(h)) if h.index == idx => {
                            Some((h.target, h.preview(pos, !ui.input(|i| i.modifiers.shift))))
                        }
                        _ => None,
                    };
                    crate::boxes::paint(
                        &clip,
                        n,
                        frame,
                        None,
                        draft,
                        true,
                        gallery.box_sources.texture(id.as_deref(), n),
                    );
                    if (res.hovered() || res.drag_started())
                        && frame.contains(at)
                        && hit(at) == Some(idx)
                    {
                        box_hit = crate::boxes::Hold::begin(idx, n, frame, at, None, false);
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                    }
                } else if let Some(view) = director {
                    let hot = res.hovered() && area.contains(pos);
                    let slot = view.draw(&clip, area, z, hot.then_some(pos));
                    if hot {
                        hovered_director = Some((idx, slot))
                    }
                } else if let Some(board) = board {
                    let hot = res.hovered() && area.contains(pos);
                    board.draw(&clip, area, z, hot);
                    if hot {
                        hovered_widget = Some((idx, board.slot));
                    }
                } else if prompts || split {
                    // TextToList 在主文本框下预留单独的分隔符栏。五段提示词则均分高度。
                    let step = if split {
                        (area.height() - 38. * z).max(22. * z)
                    } else {
                        prompt_step(rect.height() / z, offset) * z
                    };
                    let count = if split { 2 } else { 5 };
                    for j in 0..count {
                        let height = if split && j == 1 { 38. * z } else { step };
                        let row = Rect::from_min_size(
                            area.min + vec2(0., step * j as f32),
                            vec2(area.width(), height - 4. * z),
                        )
                        .intersect(area);
                        if !row.is_positive() {
                            break;
                        }
                        let name = if split {
                            ["text", "delimiter"][j].to_owned()
                        } else {
                            format!("prompt_{}", j + 1)
                        };
                        // 对象型控件序号来自键表，不能依赖 JSON 对象恰好按屏幕顺序排列。
                        let slot = keys.iter().position(|k| k == &name).unwrap_or(j);
                        let v = if values.is_object() {
                            &values[&name]
                        } else {
                            &values[slot]
                        };
                        let driven = linked(&name);
                        let hot = !driven && res.hovered() && row.contains(pos) && v.is_string();
                        if hot {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                            hovered_widget = Some((idx, slot));
                        }
                        clip.rect_filled(
                            row,
                            4,
                            if hot {
                                C::from_rgb(36, 48, 66)
                            } else {
                                C::from_rgb(26, 28, 34)
                            },
                        );
                        if z > 0.4 {
                            let body = clip.with_clip_rect(row.intersect(clip.clip_rect()));
                            label(
                                &body,
                                row.min + vec2(7., 10.) * z,
                                &name,
                                11.5 * z,
                                BLUE,
                                false,
                            );
                            if driven {
                                label(
                                    &body,
                                    row.right_top() + vec2(-7., 10.) * z,
                                    "来自上游",
                                    11.5 * z,
                                    DIM,
                                    true,
                                );
                            } else if row.height() > 30. * z
                                && let Some(s) = v.as_str()
                            {
                                let field = Rect::from_min_max(
                                    row.min + vec2(7., 21.) * z,
                                    row.max - vec2(7., 2.) * z,
                                );
                                let font = 13. * z;
                                // 分隔符栏太窄时仍可用常规参数窗口编辑。
                                if !split || j == 0 {
                                    self.fields.push(TextField {
                                        structured: false,
                                        node: idx,
                                        slot,
                                        rect: field,
                                        font,
                                    });
                                }
                                // 焦点内的 TextEdit 已绘制全文和选区，无需再排版一层被遮住的预览。
                                if self.editing != Some(field) {
                                    preview(&body, field, s, font, FG, 480);
                                }
                            }
                        }
                    }
                } else if n["type"] == extensions::TRIGGER
                    && z > 0.4
                    && keys.iter().any(|k| k == "toggle_trigger_words")
                {
                    let hot = res.hovered() && area.contains(pos) && hit(pos) == Some(idx);
                    if let Some(tag) =
                        self.triggers
                            .paint(&clip, idx, n, area, z, hot.then_some(pos))
                    {
                        tag_hit = Some(tag);
                    }
                } else if loader {
                    let items = extensions::rows(values, keys);
                    let first = self.lora_scroll.get(&key(&n["id"])).copied().unwrap_or(0);
                    let preview = match self.drag {
                        Some(Drag::Lora(hold)) if hold.index == idx => hold.edit(pos),
                        _ => None,
                    };
                    let cursor = (res.hovered() || res.drag_started()).then_some(at);
                    let hit = lora::List {
                        index: idx,
                        area,
                        z,
                        first,
                        items,
                    }
                    .draw(&clip, cursor, preview);
                    if let Some(hold) = hit.hold {
                        lora_hit = Some(hold);
                    }
                    if hit.all {
                        all_loras = Some(idx);
                    }
                    if let Some(i) = hit.toggle {
                        hovered_lora = Some((idx, i));
                    }
                    if let Some((i, edit)) = hit.weight {
                        hovered_weight = Some((idx, i, edit));
                    }
                    if res.hovered()
                        && area.contains(pos)
                        && !hit.handle
                        && let Some(j) = keys.iter().position(|k| k == "loras")
                    {
                        hovered_widget = Some((idx, j));
                    }
                } else if let Some(sources) = layout.exposed.get(&idx) {
                    let (cols, lines) = preview_grid(sources.len());
                    let size = area.size() / vec2(cols, lines);
                    let pointer = if res.hovered() && area.contains(pos) && hit(pos) == Some(idx) {
                        pos
                    } else {
                        Pos2::new(-1e6, -1e6)
                    };
                    for (j, source) in sources.iter().enumerate() {
                        let origin = area.min
                            + size * vec2((j % cols as usize) as f32, (j / cols as usize) as f32);
                        let cell = Rect::from_min_size(origin, size).shrink(2. * z);
                        if !cell.is_positive() || !cell.intersects(clip.clip_rect()) {
                            continue;
                        }
                        clip.rect_filled(cell, 4. * z, C::from_rgb(28, 30, 36));
                        if let Some(i) = gallery.grid(source, &clip, cell, pointer, z) {
                            hovered_image = Some((idx, source.clone(), i));
                        }
                        if sources.len() > 1 && cell.width() > 70. * z && z > 0.4 {
                            let text = format!("#{source}");
                            let badge = Rect::from_min_size(
                                cell.min + vec2(4., 4.) * z,
                                vec2((text.len() as f32 * 7. + 12.) * z, 18. * z),
                            )
                            .intersect(cell);
                            #[cfg(all(windows, feature = "metrics"))]
                            if self.probe.is_some() {
                                self.source_badges.insert(source.clone(), badge);
                            }
                            clip.rect_filled(badge, 3. * z, C::from_black_alpha(184));
                            label(
                                &clip.with_clip_rect(badge.intersect(clip.clip_rect())),
                                badge.left_center() + vec2(5. * z, 0.),
                                &text,
                                11. * z,
                                FG,
                                false,
                            );
                        }
                    }
                } else if let Some(id) = id
                    && gallery.nodes.contains_key(&id)
                {
                    let pointer = if res.hovered() {
                        pos
                    } else {
                        Pos2::new(-1e6, -1e6)
                    };
                    // 自动测量以可见视频为目标；正常操作严格按缩略图命中。
                    if self.probe.is_some()
                        && gallery.nodes[&id].first().is_some_and(|f| {
                            f.original
                                .as_ref()
                                .and_then(|o| o.media)
                                .is_some_and(|m| m.video)
                        })
                    {
                        self.hover_media = Some((id.clone(), 0));
                    }
                    if n["type"] == "ImageCompare"
                        && let Some(view) = gallery.comparisons.get(&id)
                    {
                        let pointer = if hit(pos) == Some(idx) {
                            pointer
                        } else {
                            Pos2::new(-1e6, -1e6)
                        };
                        // 窗口诊断仅移动比较线，不向实际桌面发送指针事件。
                        let pointer = if let Some(t) = self.probe {
                            pos2(
                                area.center().x + area.width() * 0.43 * (t * 2.).sin(),
                                area.center().y,
                            )
                        } else {
                            pointer
                        };
                        view.paint(
                            &gallery.nodes[&id],
                            &clip,
                            area,
                            pointer,
                            !hand && res.clicked(),
                            z,
                        );
                        compare_areas.push((idx, area));
                    } else if let Some(i) = gallery.grid(&id, &clip, area, pointer, z) {
                        hovered_image = Some((idx, id, i));
                    }
                } else if let Some(output) = result_text
                    && z > 0.45
                {
                    clip.rect_filled(area, 4, C::from_rgb(30, 32, 38));
                    #[cfg(feature = "metrics")]
                    let _span = crate::probe::text_time::start();
                    let content = area.shrink(5. * z);
                    let galley = clip.layout(
                        output.chars().take(1200).collect(),
                        FontId::proportional((13. * z).round()),
                        FG,
                        content.width(),
                    );
                    clip.with_clip_rect(clip.clip_rect().intersect(content))
                        .galley(content.min, galley, FG);
                } else if matches!(
                    text(&n["type"]),
                    "PreviewImage" | "SaveImage" | "ImageCompare"
                ) {
                    clip.rect_filled(area, 5, C::from_rgb(32, 35, 42));
                    if z > 0.4 {
                        clip.text(
                            area.center(),
                            Align2::CENTER_CENTER,
                            // 即使尚未运行，反复缩放也会不断为占位文字生成新字形。
                            // 与只读文本共用物理字号分档，图片内容和节点边界保持原坐标。
                            "运行后显示预览",
                            show_font(z, clip.pixels_per_point()),
                            DIM,
                        );
                    }
                } else if n["type"] == extensions::SHOW {
                    clip.rect_filled(area, 4, C::from_rgb(30, 32, 38));
                    if z > 0.45 {
                        #[cfg(feature = "metrics")]
                        let _span = crate::probe::text_time::start();
                        let galley = clip.layout(
                            show_excerpt(&values[0]),
                            show_font(z, clip.pixels_per_point()),
                            FG,
                            area.width(),
                        );
                        clip.with_clip_rect(clip.clip_rect().intersect(area))
                            .galley(area.min, galley, FG);
                    }
                } else if multiline
                    && z > 0.45
                    && let Some(s) = first_value.as_str()
                {
                    clip.rect_filled(area, 4, C::from_rgb(30, 32, 38));
                    let field = area.shrink(4. * z);
                    let font = (13. * z).round();
                    if linked(first_key) {
                        preview(
                            &clip,
                            field,
                            "来自上游 · 断开后使用本地文本",
                            font,
                            BLUE,
                            48,
                        );
                    } else {
                        if area.contains(pos) && res.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                            hovered_widget = Some((idx, 0));
                        }
                        self.fields.push(TextField {
                            structured: false,
                            node: idx,
                            slot: 0,
                            rect: field,
                            font,
                        });
                        if let Some(cache) = layout.notes.get(&idx) {
                            if self.editing != Some(field) {
                                let doc = cache.get_or_init(|| {
                                    crate::notes::Document::parse(s, n["type"] == "MarkdownNote")
                                });
                                let scroll = self.note_scroll.entry(key(&n["id"])).or_default();
                                #[cfg(feature = "metrics")]
                                let _span = crate::probe::text_time::start();
                                let (overflow, link) = doc.paint(&clip, field, z, scroll, pos);
                                if overflow {
                                    self.note_areas.push((idx, field));
                                }
                                if let Some(link) = link
                                    && res.hovered()
                                {
                                    hovered_link = Some((idx, link));
                                }
                            }
                        } else {
                            preview(&clip, field, s, font, DIM, 1200);
                        }
                    }
                }
            }
            if mode.is_some() {
                clip.rect_filled(
                    Rect::from_min_max(head.left_bottom(), rect.max),
                    radius,
                    C::from_black_alpha(107),
                );
            }
            if !pinned(n) {
                clip.line_segment(
                    [rect.max - vec2(10., 3.), rect.max - vec2(3., 10.)],
                    (1., DIM),
                );
            }
            draw_ports(idx, &mut blocks);
        }
        flush(&mut blocks);
        let group_hit = |at: Pos2| {
            groups
                .iter()
                .rev()
                .find(|(_, head, _)| head.contains(at))
                .copied()
        };

        // 绘制与缩放仍走普通路径。先于 Alt 复制、插槽拆线、控件点击和右键菜单
        // 分流，手形工具不产生修改工作流的 Action。
        if hand {
            self.middle_press = None;
        } else if let Some(action) = self.middle_port(&res, layout, g) {
            self.empty_click = None;
            actions.push(action);
            return actions;
        }
        if zooming {
            return actions;
        }
        if hand {
            let pick = if res.clicked() {
                hit(pos)
                    .map(hand::Pick::Node)
                    .or_else(|| point_at(pos).map(|m| hand::Pick::Point(m.id)))
                    .or_else(|| group_hit(pos).map(|(i, _, _)| hand::Pick::Group(i)))
            } else {
                None
            };
            self.hand_input(
                &res,
                &p,
                pos,
                at,
                pick,
                hand::Targets {
                    nodes: &rects,
                    groups: &groups,
                    marks,
                },
            );
            return actions;
        }
        let grip = |at: Pos2| {
            groups
                .iter()
                .rev()
                .find(|(_, _, rect)| {
                    let edge = rect.max - at;
                    rect.contains(at) && edge.x + edge.y <= 10. * z
                })
                .copied()
        };
        if let Some((idx, link)) = &hovered_link
            && hit(pos) == Some(*idx)
            && !res.dragged()
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            res.clone().on_hover_text_at_pointer(link.as_ref());
        }
        if let Some((idx, hint)) = clipped_value
            && !res.dragged()
            && hit(pos) == Some(idx)
        {
            res.clone().on_hover_text_at_pointer(hint);
        }
        if self.probe.is_none()
            && !res.dragged()
            && let Some((owner, id, target)) = &hovered_image
            && hit(pos) == Some(*owner)
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            // 翻页与关闭按钮不应触发视频解码。指针离开实际图像后停止悬停播放。
            self.hover_media = target.image().map(|i| (id.clone(), i));
        }
        let pick_socket = |at: Pos2, pressing: bool| {
            // 精确端口只在所属节点没有被更上层节点挡住时生效。子图边界
            // 画在所有普通节点之下。没有靠近插槽时不必扫描节点矩形。
            ports
                .iter()
                .rev()
                .find(|pt| {
                    let near = if pressing && let Some(i) = pt.idx {
                        slots::pressed(pt, &nodes[i], at - pt.at, z)
                    } else {
                        pt.at.distance(at) < (8. * z).max(5.)
                    };
                    near && pt.idx.is_none_or(|i| !collapsed(&nodes[i]))
                        && hit(at).is_none_or(|top| pt.idx.is_some_and(|idx| idx >= top))
                })
                .copied()
        };
        // 只扩展起拖和按下手势。保留圆点单击断线、双击提取参数及松手选槽的原有范围。
        let socket = |at| pick_socket(at, false);
        let press_socket = |at| pick_socket(at, true);
        if layout.links.invalid {
            label(
                &p,
                r.min + vec2(14., 18.),
                "分线点无法解析，暂按直连显示",
                14.,
                C::YELLOW,
                false,
            );
        }
        // 点击菜单后指针已经离开曲线。仅在菜单打开时记录目标，避免每帧重新拾取。
        if numeric_drag.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        } else if self.drag.is_none()
            && let Some((i, _, side)) = number_hit
                .map(|(i, j, _, side)| (i, j, side))
                .or(choice_hit)
            && hit(at) == Some(i)
            && press_socket(at).is_none()
        {
            ui.ctx()
                .set_cursor_icon(if side == 0 && number_hit.is_some() {
                    egui::CursorIcon::ResizeHorizontal
                } else {
                    egui::CursorIcon::PointingHand
                });
        }
        let mods = ui.input(|i| i.modifiers);
        // 原版在按下时就复制，不能等到 egui 达到拖动阈值再读取 Alt。
        // 普通节点端口属于节点。保留空格平移、曲线分线和 Ctrl+Alt 组合的优先级。
        let primary = egui::PointerButton::Primary;
        if let Some((origin, pressed)) = ui.input(|i| {
            i.events.iter().rev().find_map(|e| match e {
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed: true,
                    modifiers,
                } if *button == primary => Some((*pos, *modifiers)),
                _ => None,
            })
        }) {
            self.group_press_ctrl = pressed.command || pressed.ctrl;
            self.press_modifiers = pressed;
            self.break_press = None;
            // LiteGraph 在按下时断开，而非等到拖过阈值或松开。只响应裸露的
            // 普通端口，子图边界、空格平移、手形工具和 Ctrl+Alt+Shift 保持原行为。
            if self.drag.is_none()
                && self.group_press_ctrl
                && pressed.alt
                && !pressed.shift
                && (res.is_pointer_button_down_on() || res.clicked_by(primary))
                && !ui.input(|i| i.key_down(egui::Key::Space))
                && let Some(pt) = press_socket(origin)
                && let Some(index) = pt.idx
            {
                self.empty_click = None;
                self.break_press = Some(pt);
                actions.push(Action::DisconnectPort(index, pt.slot, pt.out));
            }
        }
        let breaking = self.break_press;
        // 拖动画布模式下，按下时已有 Ctrl 会在端口前捕获框选。松键不能把本次操作
        // 改成接线。Ctrl+Alt 断线、可选的三键反向接线和更早捕获的缩放分别处理。
        let ctrl_select = self.group_press_ctrl && !self.press_modifiers.alt;
        if !ui.input(|i| i.pointer.primary_down() && i.focused) {
            self.break_press = None;
        }
        if breaking.is_some() && res.clicked_by(primary) {
            return actions;
        }
        if ctrl_select
            && res.clicked_by(primary)
            && let Some(idx) = press_socket(pos).and_then(|pt| pt.idx)
        {
            // Ctrl 单击只切换所属节点的选中状态，不能同时断开已有输入或编辑控件。
            self.empty_click = None;
            self.toggle_item(hand::Pick::Node(idx));
            return actions;
        }
        if self.drag.is_none()
            && (res.is_pointer_button_down_on() || res.clicked_by(primary))
            && let Some(origin) = ui.input(|i| {
                if i.key_down(egui::Key::Space) {
                    return None;
                }
                i.events.iter().find_map(|e| match e {
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed: true,
                        modifiers,
                    } if *button == primary
                        && modifiers.alt
                        && !modifiers.ctrl
                        && !modifiers.command =>
                    {
                        Some(*pos)
                    }
                    _ => None,
                })
            })
            // Alt 在输入、输出及控件圆点按下都复制节点。子图的边界插槽
            // 没有可复制的节点。普通输入启用扩展后可用 Ctrl+Alt+Shift 重选来源。
            && press_socket(origin).is_none_or(|pt| pt.idx.is_some())
            && let Some(index) = hit(origin)
        {
            actions.push(Action::CloneNode(index, (pos - origin) / z));
            self.edge_pan.reset();
            self.drag = Some(Drag::CloneNode {
                last: pos,
                copy: None,
            });
        }
        if let Some(Drag::CloneNode { last, copy }) = self.drag {
            // 只移动副本。拖动中发生撤销或切页会由 suspend 结束捕获。
            let held = ui.input(|i| i.pointer.primary_down());
            if let Some(index) = copy
                && self.selected == [index]
                && self.points.is_empty()
                && let Some(node) = nodes.get(index)
                && !pinned(node)
                && let Some(cursor) = res
                    .interact_pointer_pos()
                    .or_else(|| ui.input(|i| i.pointer.interact_pos()))
            {
                let pan = self.edge_pan.tick(&res, r, cursor);
                let travel = cursor - last + pan;
                if travel != Vec2::ZERO {
                    actions.push(Action::Move(travel / z));
                }
                self.offset -= pan;
                if res.drag_stopped_by(primary)
                    && let Some(step) = snap
                {
                    actions.push(Action::Snap(Target::Nodes, step));
                }
            }
            self.drag = held.then_some(Drag::CloneNode { last: pos, copy });
            // 停在画布内部时等待指针输入，边沿的下一帧由自动平移计时器唤醒。
            if !actions.is_empty() {
                ui.ctx().request_repaint();
            }
            return actions;
        }
        // 落在节点上时单独匹配兼容端口。工具栏或边界卡片不触发空白搜索。
        let open_space = |pt| hit(pt).is_none() && socket(pt).is_none() && !boundary(pt);
        let blank_drop = res.drag_stopped()
            && r.contains(pos)
            && open_space(pos)
            && !ui.input(|i| i.key_pressed(egui::Key::Escape));
        let free =
            (res.clicked() || res.drag_started() || res.secondary_clicked()) && open_space(at);
        let badge = free
            .then(|| badges::pick(&badges, self.world(at)))
            .flatten();
        let mark = (free && badge.is_none()).then(|| point_at(at)).flatten();
        if matches!(self.drag, Some(Drag::GroupSize { .. }))
            || (self.drag.is_none()
                && res.hovered()
                && open_space(pos)
                && point_at(pos).is_none()
                && grip(pos).is_some_and(|(i, _, _)| {
                    !pinned(&g["groups"][i]) && g["groups"][i]["locked"] != true
                }))
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
        }
        // 圆形插槽优先接线，尤其是没有标题栏的旧分线节点。
        let corner = |index: usize, p: Pos2| resize::Corner::hit(&nodes[index], rects[index], p, z);
        if let Some(Drag::Resize(hold)) = self.drag {
            ui.ctx().set_cursor_icon(hold.corner.cursor());
        } else if self.drag.is_none()
            && res.hovered()
            && press_socket(pos).is_none()
            && let Some(direction) = hit(pos).and_then(|i| corner(i, pos))
        {
            ui.ctx().set_cursor_icon(direction.cursor());
        }
        let segment = if style.visible
            && badge.is_none()
            && free
            && mark.is_none()
            && (res.secondary_clicked() || mods.alt || mods.shift)
        {
            layout
                .links
                .segments
                .iter()
                .rev()
                .find(|s| s.hit(style.mode, self.screen(s.a), self.screen(s.b), z, at))
        } else {
            None
        };
        if res.secondary_clicked() {
            self.menu_position = self.world(at);
            self.menu_node = hit(pos);
            self.triggers.menu(tag_hit.clone());
            self.menu_segment = segment.map(|s| (s.piece, self.world(at)));
            // 通过分线点以前的段可能代表多条边，不猜测用户想要隐藏哪一条。
            self.menu_link = badge
                .or_else(|| {
                    segment
                        .filter(|s| s.piece.end.is_none())
                        .map(|s| s.piece.edge)
                })
                .and_then(|i| list(&g["links"]).get(i))
                .map(|l| slot(l, 0).clone());
        }
        // 整行都可右击，避免小倍率下只能命中很小的插槽。加号不是已存在的接口。
        if res.secondary_clicked() {
            for &(name, rect) in &boundaries {
                let input = name == "inputNode";
                let local = (pos.y - rect.top()) / z;
                let i = ((local - 25.) / 22.).floor();
                if rect.expand(8. * z).contains(pos)
                    && i >= 0.
                    && (i as usize) < list(&g[crate::subgraph::ports::side(input)]).len()
                {
                    actions.push(Action::Ports(input, i as usize));
                    ui.ctx().request_repaint();
                    return actions;
                }
            }
        }
        if res.clicked() || res.double_clicked() || res.secondary_clicked() {
            // 修饰键单击在原选区中切换成员。右键命中选区时保留选区供菜单操作。
            let toggle = res.clicked() && (mods.shift || mods.command || mods.ctrl);
            let keep_menu = res.secondary_clicked()
                && if let Some(i) = hit(pos) {
                    self.selected.contains(&i)
                } else if let Some(m) = mark {
                    self.points.contains(&m.id)
                } else {
                    group_hit(pos).is_some_and(|(i, _, _)| self.groups.contains(&i))
                };
            if !toggle && !keep_menu {
                self.clear_group();
            }
            let previous = self.empty_click.take();
            if res.clicked()
                && !mods.shift
                && !mods.command
                && !mods.alt
                && let Some(pt) = socket(pos)
                && !pt.out
                && let Some(idx) = pt.idx
            {
                let n = &nodes[idx];
                let slot = &n["inputs"][pt.slot];
                if slot["link"].is_null()
                    && slot["widget"]["name"].is_string()
                    && matches!(
                        text(&slot["type"]),
                        "INT" | "FLOAT" | "STRING" | "BOOLEAN" | "COMBO"
                    )
                {
                    let key = (n["id"].clone(), pt.slot);
                    if res.double_clicked() && previous.as_ref() == Some(&key) {
                        actions.push(Action::ExtractParameter(idx, pt.slot));
                    } else {
                        self.empty_click = Some(key);
                        self.selected = vec![idx];
                        self.points.clear();
                    }
                    return actions;
                }
            }
            if let Some(edge) = badge {
                if res.double_clicked() {
                    self.rename_link = Some(badges::Rename::new(g, &g["links"][edge]));
                }
            } else if let Some(m) = mark {
                // 框选后右击已选元素必须保留其它节点和分线点，供转换子图使用。
                if toggle {
                    self.toggle_item(hand::Pick::Point(m.id));
                } else if !res.secondary_clicked() || !self.points.contains(&m.id) {
                    self.selected.clear();
                    self.points.clear();
                    self.points.insert(m.id);
                }
            } else if let Some(seg) = segment
                && res.clicked()
                && mods.alt
            {
                self.selected.clear();
                self.points.clear();
                actions.push(Action::Bend(seg.piece, self.world(pos)));
            } else if let Some(pt) = socket(pos)
                && pt.idx.is_none()
            {
                if res.clicked()
                    && !pt.out
                    && let Some(id) = list(&g["outputs"][pt.slot]["linkIds"]).first()
                {
                    actions.push(Action::Detach(id.clone()));
                }
            } else if let Some(idx) = hit(pos) {
                if toggle {
                    self.toggle_item(hand::Pick::Node(idx));
                } else if !res.secondary_clicked() || !self.selected.contains(&idx) {
                    self.points.clear();
                    self.selected = vec![idx];
                }
                if res.clicked()
                    && !mods.shift
                    && !mods.command
                    && let Some((owner, src)) = upstream
                    && owner == idx
                {
                    actions.push(Action::Upstream(src));
                } else if res.clicked()
                    && let Some((owner, i)) = hovered_input
                    && owner == idx
                {
                    actions.push(if i == 0 {
                        Action::Upload(idx)
                    } else if nodes[idx]["type"] == "LoadImage" {
                        Action::Mask(idx)
                    } else {
                        Action::Media(idx)
                    });
                } else if res.clicked()
                    && let Some((owner, id, i)) = hovered_image
                    && owner == idx
                {
                    actions.push(Action::Preview(id, i));
                } else if res.clicked()
                    && let Some(tag) = tag_hit.as_ref().filter(|t| t.node == idx)
                {
                    if tag.edit {
                        self.triggers.toggle(tag.clone());
                    } else {
                        actions.push(Action::Trigger(idx, tag.row, triggers::Edit::Toggle));
                    }
                } else if res.clicked() && hovered_trigger == Some(idx) {
                    actions.push(Action::SyncTriggers(idx));
                } else if res.clicked()
                    && let Some((owner, slot)) = hovered_director
                    && owner == idx
                    && !mods.shift
                    && !mods.command
                {
                    actions.push(Action::Director(idx, slot));
                } else if res.clicked()
                    && let Some((owner, button)) = hovered_rg
                    && owner == idx
                    && !mods.shift
                    && !mods.command
                {
                    actions.push(Action::RgSeed(idx, button));
                } else if res.clicked()
                    && let Some((owner, online)) = hovered_seed
                    && owner == idx
                    && !mods.shift
                    && !mods.command
                {
                    actions.push(Action::ManualSeed(idx, online));
                } else if res.clicked()
                    && hovered_update == Some(idx)
                    && !mods.shift
                    && !mods.command
                {
                    actions.push(Action::UpdateInputs(idx));
                } else if res.clicked() && all_loras == Some(idx) && !mods.shift && !mods.command {
                    actions.push(Action::LoraList(
                        idx,
                        extensions::list_edit::Edit::ToggleAll,
                    ));
                } else if res.clicked()
                    && let Some((owner, row)) = hovered_lora
                    && owner == idx
                {
                    actions.push(Action::ToggleLora(idx, row));
                } else if res.clicked()
                    && !mods.shift
                    && !mods.command
                    && let Some((owner, row, edit)) = hovered_weight
                    && owner == idx
                {
                    actions.push(Action::LoraWeight(idx, row, edit));
                } else if res.clicked()
                    && !mods.shift
                    && !mods.command
                    && let Some((owner, link)) = hovered_link
                    && owner == idx
                {
                    self.note_link = Some(link);
                } else if res.clicked()
                    && !mods.command
                    && let Some(hold) = box_hit
                    && hold.index == idx
                {
                    actions.push(Action::BoxEdit(idx, hold.target));
                } else if res.clicked()
                    && !mods.shift
                    && !mods.command
                    && let Some((owner, j)) = hovered_widget
                    && owner == idx
                {
                    if let Some((i, slot, rule, side)) = number_hit
                        && i == idx
                        && slot == j
                        && side != 0
                    {
                        actions.push(Action::Adjust(idx, j, rule, side));
                    } else if let Some((i, slot, side)) = choice_hit
                        && i == idx
                        && slot == j
                        && side != 0
                    {
                        actions.push(Action::StepChoice(idx, j, side));
                    } else {
                        actions.push(Action::Widget(idx, j, pos));
                    }
                } else if res.double_clicked() {
                    actions.push(Action::Open(idx));
                } else if res.clicked()
                    && (collapsed(&nodes[idx])
                        || (nodes[idx]["type"] != "Reroute"
                            && !rg_route::compact(&nodes[idx], catalog)))
                    && (pos - rects[idx].min).length() < 28. * z
                {
                    actions.push(Action::State(StateChange::One(idx)));
                } else if res.clicked()
                    && let Some(pt) = socket(pos)
                    && !pt.out
                    && let Some(owner) = pt.idx
                {
                    let id = &nodes[owner]["inputs"][pt.slot]["link"];
                    if !id.is_null() {
                        actions.push(Action::Detach(id.clone()));
                    }
                }
            } else {
                let group = group_hit(pos).map(|(idx, _, _)| idx);
                if let Some(i) = group {
                    if toggle {
                        self.toggle_item(hand::Pick::Group(i));
                    } else if !keep_menu {
                        self.selected.clear();
                        self.points.clear();
                        self.groups.insert(i);
                    }
                } else if !toggle && (!res.secondary_clicked() || self.selected.len() < 2) {
                    // Ctrl 或 Shift 单击空白处保留选区，普通单击才清除。
                    self.clear_group();
                    self.selected.clear();
                    self.points.clear();
                }
                if res.double_clicked() {
                    if let Some(idx) = group {
                        actions.push(Action::GroupEdit(idx));
                    } else {
                        actions.push(Action::Search(self.world(pos)));
                    }
                }
            }
        }
        if res.drag_started() {
            self.left_disconnect_zone = false;
            self.edge_pan.reset();
            // Shift 起拖应将命中的节点或组追加到选区。先确定移动对象的并集，
            // 随后统一生成 GroupMotion，避免组内已经选中的节点被移动两遍。
            let mut previous_groups = std::mem::take(&mut self.groups);
            let pressed = if res.drag_started_by(primary) {
                self.press_modifiers
            } else {
                mods
            };
            let append = res.drag_started_by(primary)
                && pressed.shift
                && !self.group_press_ctrl
                && !pressed.alt;
            let source = press_socket(at);
            let mut keep_groups = false;
            // LiteGraph 在按下时决定是否框选。等到 egui 首次报告移动才读 Ctrl，
            // 会把原本的框选误变为移动节点、改尺寸或调值。子图边界与浮线手柄
            // 仍有各自的续接入口。启用扩展后可先开始连线再按 Ctrl 在空白处留线。
            let marquee = if res.drag_started_by(primary) {
                ctrl_select
                    && camera::Navigation::read(ui.ctx()).controls.left == navigation::Left::Panning
                    && source.is_none_or(|pt| pt.idx.is_some())
            } else {
                mods.command && !mods.alt && source.is_none()
            };
            self.drag = Some(
                if badge.is_some()
                    || res.drag_started_by(egui::PointerButton::Middle)
                    || ui.input(|i| i.key_down(egui::Key::Space))
                {
                    Drag::Pan
                } else if let Some(src) = breaking
                    && res.drag_started_by(primary)
                {
                    // 修饰键可以在按住鼠标时松开，仍从刚断开的端口发起新连线。
                    keep_groups = true;
                    let end = (src.idx, src.slot);
                    Drag::Wire(
                        if src.out {
                            LinkStart::Output(end)
                        } else {
                            LinkStart::Input(end)
                        },
                        src.at,
                    )
                } else if marquee && !(free && mark.is_none() && slot_at(at).is_some()) {
                    // Ctrl 从节点、端口、曲线或分线圆心起拖都不能移动下层节点。
                    Drag::Select(at, !mods.shift)
                } else if free
                    && mark.is_none()
                    && let Some((start, origin)) = slot_at(at)
                {
                    Drag::Wire(start, origin)
                } else if let Some(m) = mark {
                    keep_groups = self.points.contains(&m.id);
                    if !keep_groups {
                        self.selected.clear();
                        self.points.clear();
                        self.points.insert(m.id);
                    }
                    if mods.shift
                        && let Some(start) = m.resume
                    {
                        Drag::Wire(start, self.screen(m.pos))
                    } else if mods.shift && m.piece.edge < list(&g["links"]).len() {
                        Drag::Wire(LinkStart::Branch(m.piece, true), self.screen(m.pos))
                    } else {
                        actions.push(Action::Checkpoint);
                        Drag::Nodes
                    }
                } else if let Some(seg) = segment {
                    self.selected.clear();
                    self.points.clear();
                    if mods.alt {
                        actions.push(Action::Bend(seg.piece, self.world(at)));
                        Drag::Nodes
                    } else {
                        if seg.piece.edge < list(&g["links"]).len() {
                            Drag::Wire(LinkStart::Branch(seg.piece, false), at)
                        } else {
                            Drag::Fixed
                        }
                    }
                } else if let Some(src) = source {
                    self.points.clear();
                    Drag::Wire(
                        src.begin(g, pressed, release::reverse_enabled(ui.ctx())),
                        src.at,
                    )
                } else if let Some(idx) = hit(at) {
                    // 不能从固定节点发起拖动或调整尺寸，尤其不能移动选区中的其它节点。
                    // 命中插槽仍优先连线。失败的手势必须保留重做记录。
                    // 固定仅限制节点位置，仍可编辑参数。数值手势不会创建节点拖动的历史。
                    let drag = if let Some(direction) = corner(idx, at) {
                        Drag::Resize(resize::Hold::begin(
                            idx,
                            direction,
                            self.world(at),
                            &nodes[idx],
                            layout,
                            catalog,
                        ))
                    } else if let Some(hold) = box_hit
                        && hold.index == idx
                        && !mods.command
                        && !mods.alt
                    {
                        Drag::Box(hold)
                    } else if let Some(hold) = lora_hit
                        && hold.index == idx
                        && !mods.shift
                        && !mods.command
                        && !mods.alt
                    {
                        Drag::Lora(hold)
                    } else if let Some((index, slot, rule, _)) = number_hit
                        && index == idx
                        && !pressed.shift
                        && !pressed.command
                        && !pressed.ctrl
                        && !pressed.alt
                    {
                        let mut motion = numbers::Motion::new(at.x, rule);
                        motion.advance(ui, rects[index], z, pos);
                        Drag::Number {
                            index,
                            slot,
                            rule,
                            motion,
                        }
                    } else if pinned(&nodes[idx])
                        || choice_hit.is_some_and(|(i, _, _)| i == idx)
                            && !mods.shift
                            && !mods.command
                            && !mods.alt
                        || compare_areas
                            .iter()
                            .any(|(i, r)| *i == idx && r.contains(at))
                    {
                        Drag::Fixed
                    } else {
                        actions.push(Action::Checkpoint);
                        Drag::Nodes
                    };
                    // 调数值与拉伸四角只作用于命中的节点。原有的节点、分组和
                    // 分线点选区需要完整保留，不能在确定拖动对象前就替换选区。
                    keep_groups = matches!(drag, Drag::Resize(_) | Drag::Number { .. })
                        || self.selected.contains(&idx);
                    if !keep_groups {
                        if append && box_hit.is_none() {
                            self.selected.push(idx);
                            keep_groups = true;
                        } else {
                            self.points.clear();
                            self.selected = vec![idx];
                        }
                    }
                    drag
                } else if let Some((name, _)) =
                    boundaries.iter().find(|(_, rect)| rect.contains(at))
                {
                    actions.push(Action::Checkpoint);
                    Drag::Boundary(name)
                } else if let Some((index, _, _)) = grip(at) {
                    // 缩放只改边框。固定分组即使从角落拖动也不应带走相机。
                    self.selected.clear();
                    self.points.clear();
                    self.groups.insert(index);
                    let item = &g["groups"][index];
                    if pinned(item) || item["locked"] == true {
                        Drag::Fixed
                    } else {
                        let b = &item["bounding"];
                        Drag::GroupSize {
                            index,
                            start: self.world(at),
                            size: vec2(num(&b[2]), num(&b[3])),
                            edited: false,
                        }
                    }
                } else if let Some((idx, _, _)) = group_hit(at) {
                    let item = &g["groups"][idx];
                    if append {
                        previous_groups.insert(idx);
                    }
                    let selected = previous_groups.contains(&idx);
                    if !selected {
                        self.selected.clear();
                        self.points.clear();
                        self.groups.insert(idx);
                    }
                    if item["locked"] == true || pinned(item) {
                        keep_groups = selected;
                        Drag::Fixed
                    } else if selected {
                        keep_groups = true;
                        actions.push(Action::Checkpoint);
                        Drag::Nodes
                    } else if let Some(motion) = GroupMotion::begin(g, &layout.rects, idx, false) {
                        self.group_motion = Some(motion);
                        actions.push(Action::Checkpoint);
                        Drag::Group
                    } else {
                        Drag::Fixed
                    }
                } else if res.drag_started_by(primary)
                    && camera::Navigation::read(ui.ctx()).controls.left == navigation::Left::Select
                {
                    // 标准模式仅改变空白处的默认手势。端口、节点、分组、中键及
                    // 空格都已优先分流，Ctrl 框选仍保留原有的按下时判定。
                    Drag::Select(at, !mods.shift)
                } else {
                    Drag::Pan
                },
            );
            if matches!(self.drag, Some(Drag::Pan)) || keep_groups {
                self.groups = previous_groups;
            }
            // 从选中的标题、节点或分线点起拖应得到同一个成员并集。
            if matches!(self.drag, Some(Drag::Nodes)) && !self.groups.is_empty() {
                self.group_motion = Some(GroupMotion::selection(
                    g,
                    &layout.rects,
                    &self.groups,
                    &self.selected,
                    &self.points,
                ));
                self.drag = Some(Drag::Group);
            }
        }
        // 与 LiteGraph 的拖动对象和接线两条路径一致。缩放、框选和控件编辑
        // 不能触发自动平移。用同一份屏幕位移补偿选区，继续沿用一次撤销和松手吸附。
        let scrollable = matches!(
            self.drag,
            Some(Drag::Nodes | Drag::Boundary(_) | Drag::Group | Drag::Wire(..))
        );
        let pan = if scrollable {
            self.edge_pan.tick(&res, r, pos)
        } else {
            Vec2::ZERO
        };
        let delta = res.drag_delta() + pan;
        match self.drag {
            Some(Drag::Boundary(name)) if delta != Vec2::ZERO => {
                actions.push(Action::MoveBoundary(name, delta / z))
            }
            Some(Drag::Pan) => self.offset += delta,
            Some(Drag::GroupSize {
                index,
                start,
                size,
                edited,
            }) if delta != Vec2::ZERO => {
                // 基于按下时的位置，拖过最小尺寸再回拉不会累积钳位误差。
                let next = (size + (self.world(pos) - start)).max(vec2(140., 80.));
                let b = &g["groups"][index]["bounding"];
                if next.is_finite()
                    && next.x.max(next.y) < 1e8
                    && next != vec2(num(&b[2]), num(&b[3]))
                {
                    if !edited {
                        actions.push(Action::Checkpoint);
                        self.drag = Some(Drag::GroupSize {
                            index,
                            start,
                            size,
                            edited: true,
                        });
                    }
                    actions.push(Action::GroupSize(index, next));
                }
            }
            Some(Drag::Group) if delta != Vec2::ZERO => {
                if let Some(motion) = &mut self.group_motion {
                    let travel = delta / z;
                    let targets = motion.step(g, &layout.rects, travel, mods.command || mods.ctrl);
                    actions.push(Action::GroupMove(targets, travel));
                }
            }
            Some(Drag::Nodes) if delta != Vec2::ZERO => actions.push(Action::Move(delta / z)),
            Some(Drag::Resize(mut hold)) => {
                // Shift 可能在最后一帧才按下或松开。无位移时也从原始矩形重算，
                // 仅在首次有效变更时建撤销点，尺寸已触底时不吞掉用户的重做记录。
                if let Some(node) = nodes.get(hold.index)
                    && !pinned(node)
                    && !collapsed(node)
                    && let Some((origin, size)) = hold.next(self.world(pos), snap)
                    && (pair(&node["pos"]) != [origin.x, origin.y]
                        || pair(&node["size"]) != [size.x, size.y])
                {
                    if !hold.edited {
                        actions.push(Action::Checkpoint);
                        hold.edited = true;
                        self.drag = Some(Drag::Resize(hold));
                    }
                    actions.push(Action::Resize(hold.index, origin, size));
                }
            }
            Some(Drag::Select(start, allow_links)) => {
                let selection = Rect::from_two_pos(start, pos);
                self.select_rect(
                    &p,
                    selection,
                    hand::Targets {
                        nodes: &rects,
                        groups: &groups,
                        marks,
                    },
                );
                // 框选以节点、分线点、子图边界和完整分组优先。只有空白框才取线，
                // 计算多段曲线路径的代价也只在鼠标松手这一帧支付。
                if res.drag_stopped()
                    && style.visible
                    && allow_links
                    && !mods.shift
                    && !mods.alt
                    && self.selected.is_empty()
                    && self.points.is_empty()
                    && self.groups.is_empty()
                    && !boundaries
                        .iter()
                        .any(|(_, rect)| selection.intersects(*rect))
                    && ui.input(|i| i.focused && !i.key_pressed(egui::Key::Escape))
                {
                    self.wires = marquee::Selection::collect(
                        g,
                        &layout.links,
                        style.mode,
                        Rect::from_two_pos(self.world(start), self.world(pos)),
                        self.world(pos).x,
                    );
                    if self.wires.is_some() {
                        ui.ctx().request_repaint();
                    }
                }
            }
            Some(Drag::Wire(start, origin)) => {
                if matches!(start, LinkStart::MoveInput(_)) && pos.distance(origin) >= 35. * z {
                    self.left_disconnect_zone = true;
                }
                let pending = wiring::Pending::new(g, start);
                // 落点优先级与圆心拖动一致。即使无法接线，也不要把已命中的
                // 分线点当成空白处弹出节点搜索，尤其是换源时落回原根点。
                let mark = (r.contains(pos) && open_space(pos))
                    .then(|| point_at(pos))
                    .flatten();
                let drop = mark.and_then(|m| pending.point_drop(m, m.pos * z + offset));
                let target = if let Some((pt, _)) = &drop {
                    Some(*pt)
                } else if r.contains(pos) {
                    pending.target(socket(pos), hit(pos), &ports, &rects, pos)
                } else {
                    None
                };
                if moving.is_empty() {
                    moving.push(origin);
                }
                pending.paint(&p, &moving, pos, target, z, style.mode);
                if res.drag_stopped() && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    if let Some((_, action)) = drop {
                        actions.push(action);
                    } else if let Some(dst) = target {
                        if let Some(action) = pending.drop_on(dst) {
                            actions.push(action);
                        }
                    } else if blank_drop
                        && !pending.add_boundary()
                        && mark.is_none_or(|m| m.resume.is_none() && m.branches == 0)
                    {
                        let world = self.world(pos);
                        // 同一帧可能在释放鼠标后就松开 Shift。起拖时记录的修饰键
                        // 决定移动哪端，而这里必须读取释放事件本身的快照。
                        let released = ui
                            .input(|i| {
                                i.events.iter().rev().find_map(|event| match event {
                                    egui::Event::PointerButton {
                                        button: egui::PointerButton::Primary,
                                        pressed: false,
                                        modifiers,
                                        ..
                                    } => Some(*modifiers),
                                    _ => None,
                                })
                            })
                            .unwrap_or(mods);
                        let options = release::Options::read(ui.ctx());
                        let wire = release::Wire {
                            start,
                            origin: self.world(origin),
                            at: world,
                        };
                        actions.push(
                            if matches!(start, LinkStart::MoveInput(_))
                                && !self.left_disconnect_zone
                            {
                                Action::ReleaseLink(wire, release::Behavior::None, options.count)
                            } else if (released.command || released.ctrl)
                                && release::park_enabled(ui.ctx())
                                && start.can_park(g)
                            {
                                Action::Park(start, world)
                            } else {
                                let behavior = if released.shift {
                                    options.shift
                                } else {
                                    options.plain
                                };
                                Action::ReleaseLink(wire, behavior, options.count)
                            },
                        );
                    }
                }
            }
            _ => {}
        }
        if let Some(wire) = self.pending_link {
            if moving.is_empty() {
                moving.push(self.screen(wire.origin));
            }
            wiring::Pending::new(g, wire.start).paint(
                &p,
                &moving,
                self.screen(wire.at),
                None,
                z,
                style.mode,
            );
        }
        // 本帧的几何和命中已用旧偏移画完。下一帧接线时，无现成连线可作为
        // 锚点的输出端口也要随视口移动，鼠标端则继续保持实际屏幕坐标。
        if pan != Vec2::ZERO {
            self.offset -= pan;
            if let Some(Drag::Wire(_, origin)) = &mut self.drag {
                *origin -= pan;
            }
        }
        if let Some(Drag::Box(hold)) = self.drag {
            if ui.input(|i| i.key_pressed(egui::Key::Escape) || !i.focused) {
                self.drag = None;
                ui.ctx().request_repaint();
            } else if res.drag_stopped() {
                actions.push(Action::BoxDrag(hold, pos, !mods.shift));
            }
        }
        if let Some(Drag::Lora(hold)) = self.drag {
            if ui.input(|i| i.key_pressed(egui::Key::Escape) || !i.focused) {
                self.drag = None;
                ui.ctx().request_repaint();
            } else if res.drag_stopped() {
                if let Some(edit) = hold.edit(pos) {
                    actions.push(Action::LoraList(hold.index, edit));
                }
            } else {
                ui.ctx()
                    .set_cursor_icon(if matches!(hold.part, lora::Part::Move(_)) {
                        egui::CursorIcon::Grabbing
                    } else {
                        egui::CursorIcon::ResizeHorizontal
                    });
            }
        }
        if let Some(Drag::Number {
            index,
            slot,
            rule,
            motion,
        }) = self.drag
        {
            if ui.input(|i| i.key_pressed(egui::Key::Escape) || !i.focused) {
                self.drag = None;
                ui.ctx().request_repaint();
            } else if res.drag_stopped() {
                let steps = motion.steps();
                if steps != 0 {
                    actions.push(Action::Adjust(index, slot, rule, steps));
                }
            }
        }
        if res.drag_stopped() {
            // 最后一帧的位移排在 Snap 之前。固定节点、框选、拖线和中键平移
            // 不参与吸附，也不会仅因按着 Shift 而产生新的历史。
            if let Some(step) = snap
                && !ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                let target = match self.drag {
                    Some(Drag::Nodes) => Some(Target::Nodes),
                    Some(Drag::Group) => self
                        .group_motion
                        .as_ref()
                        .map(|m| Target::Groups(m.members.clone())),
                    Some(Drag::Boundary(name)) => Some(Target::Boundary(name)),
                    _ => None,
                };
                if let Some(target) = target {
                    actions.push(Action::Snap(target, step));
                }
            }
            self.drag = None;
            self.group_motion = None;
        }
        res.context_menu(|ui| {
            if self.triggers.context(ui) {
                return;
            }
            if let Some(id) = &self.menu_link
                && let Some(link) = list(&g["links"]).iter().find(|l| slot(l, 0) == id)
            {
                let hidden = presentation::get(g, link)["hidden"] == true;
                if ui
                    .button(if hidden {
                        "显示此连线"
                    } else {
                        "隐藏此连线"
                    })
                    .clicked()
                {
                    actions.push(Action::LinkAppearance(
                        id.clone(),
                        presentation::Change::Hide(!hidden),
                    ));
                    ui.close();
                }
                if hidden && ui.button("重命名连线").clicked() {
                    self.rename_link = Some(badges::Rename::new(g, link));
                    ui.close();
                }
                if ui.button("断开此连线").clicked() {
                    actions.push(Action::Detach(id.clone()));
                    ui.close();
                }
                ui.separator();
            }
            if let Some((seg, at)) = self.menu_segment
                && ui.button("添加分线点    Alt+单击").clicked()
            {
                actions.push(Action::Bend(seg, at));
                ui.close();
            }
            if !self.points.is_empty()
                && self.selected.is_empty()
                && ui.button("删除分线点    Delete").clicked()
            {
                actions.push(Action::Delete);
                ui.close();
            }
            if let Some(&i) = self.selected.last()
                && nodes[i]["type"] == "Reroute"
                && ui.button("切换输出类型文字").clicked()
            {
                actions.push(Action::RouteType(i));
                ui.close();
            }
            if ui.button("添加节点").clicked() {
                actions.push(Action::Search(self.menu_position));
                ui.close();
            }
            for class in crate::notes::TYPES {
                if ui
                    .button(format!("添加{}", class_title(class, &V::Null)))
                    .clicked()
                {
                    actions.push(Action::AddNote(class, self.menu_position));
                    ui.close();
                }
            }
            if let Some(&i) = self.selected.last()
                && nodes[i]["type"] == "LoadImage"
                && ui.button("编辑遮罩…").clicked()
            {
                actions.push(Action::Mask(i));
                ui.close();
            }
            let has_pin = self.selected.iter().any(|&i| pinned(&nodes[i]));
            if let Some(i) = self.group_selection() {
                if ui.button("分组贴合内容").clicked() {
                    actions.push(Action::FitGroup(i, Grid::read(ui.ctx())));
                    ui.close();
                }
            } else if !self.selected.is_empty()
                && ui
                    .button("按内容调整节点尺寸")
                    .on_hover_text("调整所选节点，包括固定和折叠的节点。保留位置和状态。")
                    .clicked()
            {
                actions.push(Action::FitNodes);
                ui.close();
            }
            links::Style::menu(ui);
            if let Some(op) = Grid::menu(ui, !self.selected.is_empty(), has_pin) {
                actions.push(Action::Place(op, None));
            }
            if self.selected.len() >= 2 {
                use crate::layout::Placement::*;
                let anchor = self.menu_node.filter(|i| self.selected.contains(i));
                ui.separator();
                let mut choices = |ui: &mut Ui, ops: &[crate::layout::Placement], reference| {
                    if has_pin {
                        ui.weak("包含固定节点，排列时会一起移动");
                    }
                    for &op in ops {
                        if ui.button(op.label()).clicked() {
                            actions.push(Action::Place(op, reference));
                            ui.close();
                        }
                    }
                };
                ui.menu_button(
                    if anchor.is_some() {
                        "对齐到此节点"
                    } else {
                        "对齐选中节点"
                    },
                    |ui| choices(ui, &[Top, Bottom, Left, Right], anchor),
                );
                ui.menu_button("均匀分布", |ui| {
                    choices(ui, &[Vertical, Horizontal], None)
                });
            }
            if !self.selected.is_empty() || self.group_selection().is_some() {
                if let Some(preset) = colors::menu(ui, g, &self.selected, self.group_selection()) {
                    actions.push(Action::Color(preset));
                }
                for (label, change) in [
                    ("固定或取消固定    P", StateChange::Pin),
                    ("折叠或展开    Alt+C", StateChange::Collapse),
                    ("切换禁用    Ctrl+M", StateChange::Mute),
                    ("切换旁路    Ctrl+B", StateChange::Bypass),
                ] {
                    if ui.button(label).clicked() {
                        actions.push(Action::State(change));
                        ui.close();
                    }
                }
                ui.separator();
            }
            if !self.selected.is_empty() {
                if let [i] = self.selected.as_slice()
                    && !list(&nodes[*i]["outputs"]).is_empty()
                {
                    ui.menu_button("添加预览", |ui| {
                        for (port, output) in list(&nodes[*i]["outputs"]).iter().enumerate() {
                            let kind = text(&output["type"]);
                            let label =
                                format!("{} · {}  {}", port + 1, text(&output["name"]), kind);
                            if ui
                                .button(label)
                                .on_hover_text("添加并连接预览节点，不自动执行")
                                .clicked()
                            {
                                actions.push(Action::AddPreview(*i, port));
                                ui.close();
                            }
                        }
                    });
                }
                if ui
                    .add_enabled(can_submit, egui::Button::new("只运行选中的输出"))
                    .on_hover_text("仅提交选中输出及其上游依赖，沿用工具栏次数")
                    .clicked()
                {
                    actions.push(Action::RunSelected);
                    ui.close();
                }
                ui.separator();
                for (s, a) in [
                    ("编辑属性", Action::Inspect),
                    ("创建分组", Action::GroupNew(Grid::read(ui.ctx()))),
                    ("转换为子图    Ctrl+Shift+G", Action::Pack),
                    (
                        if self.selected.len() == 1
                            && matches!(nodes[self.selected[0]]["mode"].as_i64(), Some(2 | 4))
                        {
                            "展开子图并解除外层旁路或禁用"
                        } else {
                            "展开子图    Ctrl+Alt+G"
                        },
                        Action::Unpack,
                    ),
                    (
                        if self.points.is_empty() {
                            "删除节点"
                        } else {
                            "删除选区"
                        },
                        Action::Delete,
                    ),
                ] {
                    if ui.button(s).clicked() {
                        actions.push(a);
                        ui.close();
                    }
                }
            }
        });
        if let Some(selected) = &self.wires {
            selected.toolbar(ui.ctx(), self, r, &mut actions);
        }
        badges::dialog(ui.ctx(), &mut self.rename_link, &mut actions);
        if let Some(action) = self.triggers.popup(ui.ctx(), nodes) {
            actions.push(action);
        }
        if !actions.is_empty()
            || res.drag_started()
            || res.drag_stopped()
            || (self.drag.is_some() && !scrollable)
            || res.clicked()
        {
            ui.ctx().request_repaint();
        }
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn show_preview_matches_joined_prefix() {
        use serde_json::json;
        let prefix = "汉🙂".repeat(599);
        for value in [
            json!(null),
            json!([]),
            json!(["", "a", "", null, "z"]),
            json!([1, "汉\n字", "🙂"]),
            json!(prefix.repeat(2)),
            json!([prefix, "🦀more", "later"]),
            json!([format!("{prefix}a"), "unused"]),
        ] {
            let original = if let Some(batch) = value.as_array() {
                batch.iter().map(text).collect::<Vec<_>>().join("\n")
            } else {
                text(&value).to_owned()
            };
            assert_eq!(
                show_excerpt(&value),
                original.chars().take(1200).collect::<String>()
            );
        }
    }

    /// 不依赖帧率，给两套独立图集输入完全相同的缩放序列。这里只统计 CPU
    /// 位图更新区域，不能把累计像素数换算成驻留内存或显存占用。
    #[test]
    fn show_zoom_reduces_atlas_updates() {
        use egui::epaint::text::{Fonts, TextOptions};
        let options = TextOptions::default();
        let sample = "0123456789 abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOPQRSTUVWXYZ ".repeat(5);
        let measure = |snapped: bool| {
            let mut fonts = Fonts::new(options, Default::default());
            let mut updates = 0;
            let mut pixels = 0;
            for step in 0..240 {
                fonts.begin_pass(options, Default::default());
                let zoom = 0.6 + 0.3 * step as f32 / 239.;
                let font = if snapped {
                    show_font(zoom, 1.5)
                } else {
                    FontId::proportional(13. * zoom)
                };
                let galley =
                    fonts
                        .with_pixels_per_point(1.5)
                        .layout(sample.clone(), font, FG, 400. * zoom);
                assert!(galley.num_vertices > 0);
                if let Some(delta) = fonts.font_image_delta() {
                    updates += 1;
                    let [w, h] = delta.image.resolution();
                    pixels += w * h;
                }
            }
            (updates, pixels)
        };
        let old = measure(false);
        let new = measure(true);
        println!(
            "show_zoom atlas_updates={}=>{} pixels={}=>{}",
            old.0, new.0, old.1, new.1
        );
        assert!(new.0 < old.0 && new.1 < old.1);
    }

    /// 用实际界面字体跑连续缩放，记录 CPU 字体图集的修改面积。短占位文字
    /// 即使不换行也会触发图集扩容，不能只测长文本布局时间。
    #[test]
    fn show_idle_preview_atlas() {
        let measure = |snap: bool| {
            let ctx = crate::native::Cpu::new().ctx;
            let (mut updates, mut pixels, mut max_area) = (0, 0_u64, 0);
            for step in 0..600 {
                let mut input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., 120.))),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(1.5);
                let mut output = ctx.run_ui(input, |ui| {
                    let zoom = 0.85 + step as f32 / 1200.;
                    let font = if snap {
                        show_font(zoom, ui.pixels_per_point())
                    } else {
                        FontId::proportional(13. * zoom)
                    };
                    ui.painter().text(
                        pos2(300., 60.),
                        Align2::CENTER_CENTER,
                        "运行后显示预览",
                        font,
                        DIM,
                    );
                });
                assert!(!output.shapes.is_empty());
                // 同一帧可能只有局部补丁，也可能有多次更新，按位图逐个累计。
                if let Some(deltas) = output.textures_delta.set.get(&egui::TextureId::default()) {
                    for delta in deltas {
                        let [w, h] = delta.image.resolution();
                        let area = (w * h) as u64;
                        pixels += area;
                        updates += 1;
                        max_area = max_area.max(area);
                    }
                }
                output.textures_delta.clear();
            }
            (updates, pixels, max_area)
        };
        let before = measure(false);
        let after = measure(true);
        println!("idle_preview (updates,pixels,largest) before={before:?} after={after:?}");
        // 某些无中文字体的环境会将全部字符替换为同一缺字符号。
        assert!(after.0 > 0 && after.0 <= before.0 && after.1 <= before.1);
    }

    #[test]
    fn zoom_font_bounds_for_plugin_labels() {
        for dpi in [1., 1.2, 1.25, 1.5, 1.75, 2.] {
            for base in [11., 12., 13., 14., 15., 16., 20.] {
                let mut sizes = std::collections::HashSet::new();
                for step in 0..=1000 {
                    let size = base * (0.75 + step as f32 / 2000.);
                    let result = zoom_font(size, dpi).size;
                    assert!((result - size).abs() * dpi <= 0.12501);
                    sizes.insert(result.to_bits());
                }
                assert!(sizes.len() <= (2. * base * dpi).ceil() as usize + 1);
                assert!(zoom_font(base * 0.005, dpi).size > 0.);
            }
        }
    }

    #[test]
    fn show_font_tracks_physical_pixels() {
        for dpi in [1., 1.25, 1.5, 2., 2.25] {
            let mut sizes = std::collections::HashSet::new();
            for step in 0..=1000 {
                let zoom = 0.5 + step as f32 * 0.001;
                let size = show_font(zoom, dpi).size;
                assert!((size - zoom * 13.).abs() * dpi <= 0.12501);
                sizes.insert(size.to_bits());
            }
            // 同一缩放区间的图集键数应与物理尺寸范围有关，与中间经过的帧数无关。
            assert!(sizes.len() <= (52. * dpi).ceil() as usize + 1);
            assert_eq!(show_font(1., dpi).size, 13.);
        }
    }

    #[test]
    fn horizontal_curve_keeps_both_extrema() {
        for gap in [-400_f32, -10., 0., 3., 8., 20., 100.] {
            let d = crate::route_view::port_offset(Pos2::ZERO, pos2(gap, 0.)).x;
            let (left, right) = horizontal_span(0., gap, d);
            let mut samples = (f32::INFINITY, f32::NEG_INFINITY);
            for i in 0..=10000 {
                let t = i as f32 / 10000.;
                let x = 3. * t * (1. - t) * ((1. - t) * d + t * (gap - d)) + gap * t * t * t;
                samples = (samples.0.min(x), samples.1.max(x));
            }
            assert!((left - samples.0).abs() < 0.001 && (right - samples.1).abs() < 0.001);
        }
    }
    /// 换源后旧边可能保留当初连线的类型。画布应随当前链条着色，
    /// 即使中间经过几何分线点也不能回写边上的历史数据。
    #[test]
    fn legacy_route_color_preserves_file() -> anyhow::Result<()> {
        let mut doc = parse(include_str!("../examples/reroutes.json"))?;
        let i = list(&doc["links"]).iter().position(|l| l[0] == 7).unwrap();
        doc["links"][i][5] = serde_json::json!("MASK");
        let saved = doc.clone();
        let layout = Geometry::new(&doc, &V::Null, &[]);
        assert_eq!(layout.route_colors.get(&6), Some(&wire("IMAGE")));
        let edge = layout
            .links
            .segments
            .iter()
            .find(|s| s.piece.edge == i)
            .unwrap();
        assert_eq!(edge.color, wire("IMAGE"));
        assert_ne!(edge.color, wire("MASK"));
        assert_eq!(doc, saved);
        Ok(())
    }

    #[test]
    fn cursor_anchor() {
        let mut c = Canvas {
            offset: vec2(75., -100.),
            ..Default::default()
        };
        let p = pos2(165., 91.);
        let world = c.world(p);
        for ratio in [1.5, 4., 0.3, 0.05] {
            c.zoom_at(p, ratio);
            assert!(c.screen(world).distance(p) < 0.001);
        }
    }
}
