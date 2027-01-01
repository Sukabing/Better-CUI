//! 移动节点时用连续坐标，松手后才取整。直接在每一帧取整会丢失
//! 低速拖动的小位移，尤其在高倍率和大网格下容易把节点卡在原处。
//! 四角缩放单独保留按下时的边界，预览吸附和松手时均从原始坐标计算。
use super::Placement;
use crate::{
    canvas::pinned,
    graph::{list, pair, set_pair},
};
use anyhow::{Result, ensure};
use egui::{Context, Id, Ui};
use serde_json::{Value as V, json};
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub struct Grid {
    pub(crate) step: u16,
    pub(crate) always: bool,
    pub(crate) padding: u8,
}
impl Default for Grid {
    fn default() -> Self {
        Self {
            step: 10,
            always: false,
            padding: 10,
        }
    }
}
impl Grid {
    /// 设置在窗口内共享。切换标签和进入子图不重置，也不写入用户工作流。
    fn id() -> Id {
        Id::unique("canvas_snap_settings")
    }
    pub(crate) fn read(ctx: &Context) -> Self {
        ctx.data(|d| d.get_temp(Self::id()).unwrap_or_default())
    }
    pub(crate) fn set(self, ctx: &Context) {
        ctx.data_mut(|d| d.insert_temp(Self::id(), self));
        ctx.request_repaint();
    }
    pub fn active(ctx: &Context, shift: bool) -> Option<f32> {
        let opt = Self::read(ctx);
        (opt.always || shift).then_some(f32::from(opt.step))
    }
    /// 原版对已在图内的分组向外取整两个角。新组先按内容确定大小，
    /// 加入图时才吸附左上角。标题额外占用 30 单位，和标题字号无关。
    pub(crate) fn group_bounds(self, contents: egui::Rect, existing: bool) -> Result<[f32; 4]> {
        let mut r = contents.expand(f32::from(self.padding));
        r.min.y -= 30.;
        let mut size = r.size();
        if self.always {
            let step = f32::from(self.step);
            if existing {
                r.min.x = (r.min.x / step).floor() * step;
                r.min.y = (r.min.y / step).floor() * step;
                r.max.x = (r.max.x / step).ceil() * step;
                r.max.y = (r.max.y / step).ceil() * step;
                size = r.size();
            } else {
                r.min = egui::pos2(round(r.min.x, step), round(r.min.y, step));
            }
        }
        let b = [r.min.x, r.min.y, size.x, size.y];
        ensure!(
            b.iter().all(|v| v.abs() < 1e8) && size.x > 0. && size.y > 0.,
            "分组边界超出画布范围"
        );
        Ok(b)
    }

    #[cfg(test)]
    pub(crate) fn fixture(padding: u8, step: Option<u16>) -> Self {
        Self {
            padding,
            step: step.unwrap_or(10),
            always: step.is_some(),
        }
    }

    pub fn menu(ui: &mut Ui, selected: bool, pins: bool) -> Option<Placement> {
        let mut result = None;
        ui.menu_button("网格与微移", |ui| {
            let mut opt = Self::read(ui.ctx());
            let changed = ui
                .checkbox(&mut opt.always, "拖动和缩放节点时自动吸附")
                .changed();
            let edited = ui
                .horizontal(|ui| {
                    ui.label("网格间距");
                    ui.add(egui::DragValue::new(&mut opt.step).range(1..=500))
                        .changed()
                })
                .inner;
            let padding = ui
                .add(egui::Slider::new(&mut opt.padding, 0..=100).text("分组边距"))
                .changed();
            if changed || edited || padding {
                opt.set(ui.ctx());
            }
            ui.weak("拖动时按住 Shift，松手吸附");
            if selected {
                ui.separator();
                if pins {
                    ui.weak("微移会一起移动固定节点");
                }
                let d = opt.step as i16;
                for op in [
                    Placement::MoveY(-d),
                    Placement::MoveY(d),
                    Placement::MoveX(-d),
                    Placement::MoveX(d),
                ] {
                    if ui.button(op.label()).clicked() {
                        result = Some(op);
                        ui.close();
                    }
                }
            }
        });
        result
    }
}

/// 标识刚结束的拖动。线头续接、框选和相机平移都不产生吸附动作。
#[derive(Clone)]
pub enum Target {
    Nodes,
    Groups(std::sync::Arc<super::groups::Members>),
    Boundary(&'static str),
}

/// 对应 JavaScript Math.round，负数恰好在半格时向正方向取整。
pub(crate) fn round(v: f32, step: f32) -> f32 {
    (((v as f64) / (step as f64) + 0.5).floor() * step as f64) as f32
}

fn snapped([x, y]: [f32; 2], step: f32) -> Result<[f32; 2]> {
    let next = [round(x, step), round(y, step)];
    ensure!(next.iter().all(|x| x.abs() < 1e8), "吸附位置超出画布范围");
    Ok(next)
}

/// 接续最后一次位移，复用同一个撤销点。组的成员独立于 UI 选区，松手时即使
/// 按着 Ctrl 也要吸附内部节点和子组，不能只取最后一段位移涉及的对象。
pub fn finish(
    graph: &mut V,
    selection: &[usize],
    points: &HashSet<u64>,
    target: Target,
    step: f32,
) -> Result<()> {
    ensure!((1. ..=500.).contains(&step), "无效网格间距");
    let (selection, points) = match &target {
        Target::Groups(m) => (m.nodes.as_slice(), &m.points),
        _ => (selection, points),
    };
    let moves = matches!(target, Target::Nodes | Target::Groups(_));
    let mut updates = vec![];
    if moves {
        for &i in selection {
            let n = &graph["nodes"][i];
            ensure!(n.is_object(), "拖动选区已失效");
            if !pinned(n) {
                updates.push((i, snapped(pair(&n["pos"]), step)?));
            }
        }
    }
    // 先计算所有位置，仅在验证成功后写入。分组和子图卡片的后两个分量为尺寸。
    // 子框和外框分别取最近网格点。只平移外框的取整差值会保留子框原有的偏移。
    let snap_frame = |item: &V| {
        (!pinned(item) && item["locked"] != true && list(&item["bounding"]).len() >= 4)
            .then(|| snapped(pair(&item["bounding"]), step))
            .transpose()
    };
    let mut frames = Vec::new();
    if let Target::Groups(members) = &target {
        for &i in &members.frames {
            if let Some(pos) = snap_frame(&graph["groups"][i])? {
                frames.push((i, pos));
            }
        }
    }
    let boundary = match target {
        Target::Boundary(name) => snap_frame(&graph[name])?.map(|pos| (name, pos)),
        _ => None,
    };
    if moves && !points.is_empty() {
        // 原版分线点位于槽位基线（20 × 0.7）。若直接对 y 取整，
        // 水平直线在吸附后会出现细小折角。
        crate::routes::map_positions(graph, points, |p| {
            egui::pos2(round(p.x, step), round(p.y - 14., step) + 14.)
        })?;
    }
    for (i, p) in updates {
        set_pair(&mut graph["nodes"][i]["pos"], p);
    }
    for (i, [x, y]) in frames {
        let b = &mut graph["groups"][i]["bounding"];
        b[0] = json!(x);
        b[1] = json!(y);
    }
    if let Some((name, [x, y])) = boundary {
        let b = &mut graph[name]["bounding"];
        b[0] = json!(x);
        b[1] = json!(y);
    }
    Ok(())
}
