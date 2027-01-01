//! 数值行的步进规则和绘制。目录解析随画布布局缓存，拖动时只计算预览。
//! 每一次提交都重新检查控件和连线，不能把拖动过程中出现的新声明当作旧控件。
use super::*;
use serde_json::json;
use std::sync::LazyLock;

mod arithmetic;
mod input;
pub(crate) use input::edit;

/// 仅为离线且控件名称已知的核心节点保留范围与步长。来自隔离后端的
/// /object_info 数值字段，不参与编译、补值或缺失节点判断。在线声明始终优先。
pub(crate) static OFFLINE: LazyLock<V> = LazyLock::new(|| {
    serde_json::from_str(include_str!("number_defaults.json")).expect("内置数值声明")
});

/// 原版 NumberWidget 按每次移动的落点判断是否进入箭头区。节点边界随画布
/// 缩放，步长按屏幕逻辑像素计。离开箭头区后只恢复当前一步，不补算跳过的距离。
#[derive(Clone, Copy)]
pub(super) struct Motion {
    last: f32,
    pixels: f32,
    limits: [f32; 2],
}

impl Motion {
    pub(super) fn new(x: f32, rule: Rule) -> Self {
        // 原版逐次移动限幅。用相对步数保存拖动范围，预览和松手仍走同一个
        // Rule::adjust。先在 i128 中做差，避免大种子临近 u64 上界时丢掉低位。
        let (low, high) = match rule {
            Rule::Integer {
                value,
                min,
                max,
                step,
            } => (
                ((min - value) as f64 / step as f64) as f32,
                ((max - value) as f64 / step as f64) as f32,
            ),
            Rule::Float {
                value,
                min,
                max,
                step,
                ..
            } => (((min - value) / step) as f32, ((max - value) / step) as f32),
        };
        Self {
            last: x,
            pixels: 0.,
            // 保留抵达边界的最后一步。旧图中的值可能已超出新目录范围，
            // 此时零位移也必须有效，不能仅因按下或松开而改写参数。
            limits: [low.floor().min(0.), high.ceil().max(0.)],
        }
    }

    pub(super) fn steps(self) -> i32 {
        self.pixels.round() as i32
    }

    /// 同一绘制帧可能收到多次移动，甚至同帧按下并跨过起拖阈值。
    /// 不能只看最后一个位置，也不能把按下前的悬停路径算进去。
    pub(super) fn advance(&mut self, ui: &Ui, rect: Rect, z: f32, pos: Pos2) {
        let mut step = |x: f32| {
            let dx = x - self.last;
            self.last = x;
            if x <= rect.left() - 3. * z
                || x >= rect.right() + 3. * z
                || (x >= rect.left() + 40. * z && x <= rect.right() - 40. * z)
            {
                // 不积累越界距离。到达上下限后，反方向的下一步立即生效。
                self.pixels = (self.pixels + dx).clamp(self.limits[0], self.limits[1]);
            }
        };
        ui.input(|i| {
            let events = &i.events;
            let start = events
                .iter()
                .rposition(|e| {
                    matches!(
                        e,
                        egui::Event::PointerButton {
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            ..
                        }
                    )
                })
                .map_or(0, |j| j + 1);
            for e in &events[start..] {
                if let egui::Event::PointerMoved(p) = e {
                    step(p.x);
                }
            }
        });
        // 松开事件可能直接携带最后的位移。与上一事件重合时增量自然为零。
        step(pos.x);
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Rule {
    Integer {
        value: i128,
        min: i128,
        max: i128,
        step: i128,
    },
    Float {
        value: f64,
        min: f64,
        max: f64,
        step: f64,
        round: f64,
        digits: usize,
    },
}

/// 种子可占满 u64，不能经 f64 来回转换。也接受旧画布把整数保存为 512.0 的情况。
fn integer(v: &V) -> Option<i128> {
    v.as_i64()
        .map(i128::from)
        .or_else(|| v.as_u64().map(i128::from))
        .or_else(|| {
            let x = v.as_f64()?;
            (x.fract() == 0. && x.abs() < 9_007_199_254_740_992.).then_some(x as i128)
        })
}

// 算式和拖动共用声明的步长与精度。先限幅再减最小值，大整数中间结果也不会溢出。
fn snap_int(raw: i128, min: i128, max: i128, step: i128) -> i128 {
    let shifted = raw.clamp(min, max) - min;
    (min + ((shifted + step / 2) / step) * step).clamp(min, max)
}

fn half_up(x: f64) -> f64 {
    x.floor() + if x - x.floor() >= 0.5 { 1. } else { 0. }
}

fn snap_float(raw: f64, min: f64, max: f64, round: f64, digits: usize) -> Option<f64> {
    let mut next = raw.clamp(min, max);
    if round > 0. {
        let rounded = half_up(next / round) * round;
        next = format!("{rounded:.digits$}")
            .parse::<f64>()
            .ok()?
            .clamp(min, max);
    }
    next.is_finite().then_some(next)
}

impl Rule {
    pub(super) fn directions(self) -> [bool; 2] {
        match self {
            Rule::Integer {
                value, min, max, ..
            } => [value > min, value < max],
            Rule::Float {
                value, min, max, ..
            } => [value > min, value < max],
        }
    }

    pub(crate) fn read(value: &V, spec: &V) -> Option<Self> {
        let opt = &spec[1];
        if !crate::prompt::widget(spec)
            || !matches!(text(&opt["display"]), "" | "number")
            || ["read_only", "disabled", "hidden"]
                .iter()
                .any(|k| opt[*k] == true)
        {
            return None;
        }
        match text(&spec[0]) {
            "INT" => {
                let value = integer(value)?;
                let min = integer(opt.get("min").unwrap_or(&json!(0)))?;
                let max = integer(opt.get("max").unwrap_or(&json!(2048)))?;
                let step = integer(opt.get("step").unwrap_or(&json!(1)))?;
                (min <= max && step > 0).then_some(Self::Integer {
                    value,
                    min,
                    max,
                    step,
                })
            }
            "FLOAT" => {
                let value = value.as_f64()?;
                let number = |k: &str, fallback| opt.get(k).map_or(Some(fallback), V::as_f64);
                let min = number("min", 0.)?;
                let max = number("max", 2048.)?;
                let step = number("step", 0.5)?;
                if step <= 0. || min > max {
                    return None;
                }
                let digits = (-step.log10().floor()).max(0.) as usize;
                if digits > 15 {
                    return None;
                }
                let mut round = number("round", 0.)?;
                if round == 0. && digits > 0 {
                    round = 10_f64.powi(-(digits as i32));
                }
                Some(Self::Float {
                    value,
                    min,
                    max,
                    step,
                    round,
                    digits,
                })
            }
            _ => None,
        }
    }

    /// 预览和最终写回必须使用相同的计算。边界或回到起点时不产生空历史。
    /// 整数以最小值为步长基准，半步时向正方向取整，避免大种子丢失低位。
    pub(crate) fn adjust(self, pixels: i32) -> Option<V> {
        if pixels == 0 {
            return None;
        }
        match self {
            Self::Integer {
                value,
                min,
                max,
                step,
            } => {
                let next = snap_int(value + i128::from(pixels) * step, min, max, step);
                if next == value {
                    return None;
                }
                if next < 0 {
                    Some(json!(i64::try_from(next).ok()?))
                } else {
                    Some(json!(u64::try_from(next).ok()?))
                }
            }
            Self::Float {
                value,
                min,
                max,
                step,
                round,
                digits,
            } => {
                let next = snap_float(value + f64::from(pixels) * step, min, max, round, digits)?;
                (next != value).then(|| json!(next))
            }
        }
    }
}

/// 按弹窗的同一顺序解析 VHS 的格式参数、动态选项和提升到子图实例的控件。
/// 只有本地值可调。上游驱动、枚举、颜色和专用滑块保留原有编辑路径。
pub(crate) fn rules(
    n: &V,
    meta: &V,
    defs: &[V],
    catalog: &V,
    fields: &[String],
) -> Vec<(usize, Rule)> {
    let values = prompt::effective_values(n, meta, fields);
    let specs = crate::controls::Specs::read(n, meta);
    let moss = crate::moss::View::read(n, meta);
    fields
        .iter()
        .enumerate()
        .filter_map(|(j, k)| {
            let v = if values.is_object() {
                &values[k]
            } else {
                &values[j]
            };
            if !v.is_number()
                || k == "color"
                // 时间线派生值必须由导演台或素材更新，不提供步进和拖动。
                || crate::director::derived(n,k) || crate::director::known(n) && crate::director::internal(k)
                || crate::extensions::hidden(k)
                || crate::impact::hidden(n,k)
                || crate::filename::hidden(n,fields,k)
                || moss.as_ref().is_some_and(|v| v.hidden(n,k))
                || list(&n["inputs"])
                    .iter()
                    .any(|p| !p["link"].is_null() && (p["widget"]["name"] == *k || p["name"] == *k))
            {
                return None;
            }
            let binding = crate::subgraph::bindings::resolve(defs, n, k, catalog);
            let spec = if let Some(binding) = binding {
                if binding.field == "color" {
                    return None;
                }
                binding.spec
            } else {
                specs.get(j, k)
            };
            Some((j, Rule::read(v, spec)?))
        })
        .collect()
}

pub(super) fn cache(
    g: &V,
    defs: &[V],
    catalog: &V,
    names: &[Vec<String>],
    choices: &mut HashMap<(usize, usize), crate::controls::Choice>,
) -> HashMap<(usize, usize), Rule> {
    let mut out = HashMap::new();
    for (i, n) in crate::graph::list(&g["nodes"]).iter().enumerate() {
        if collapsed(n) {
            continue;
        }
        let inherited = crate::primitive::meta(g, n, catalog);
        let meta = inherited
            .as_ref()
            .unwrap_or_else(|| crate::controls::editor_meta(n, catalog));
        // 继承的 Primitive 类型只改变规则和候选，不改变保存参数的名称。
        let fields = &names[i];
        for (j, choice, _) in crate::controls::choices(n, meta, defs, catalog, fields, None) {
            choices.insert((i, j), choice);
        }
        for (j, rule) in rules(n, meta, defs, catalog, fields) {
            out.insert((i, j), rule);
        }
    }
    out
}

/// 使用画布绘制三角形，避免缺字和缩放后图标偏移。按钮与端口不重叠。
pub(super) fn arrows(p: &Painter, row: Rect, z: f32, enabled: [bool; 2], side: i32) {
    for step in [-1, 1] {
        let dx = step as f32;
        let x = row.center().x + dx * (row.width() * 0.5 - 10. * z);
        let anchor = pos2(x, row.center().y);
        let disabled = !enabled[usize::from(step > 0)];
        let color = if disabled {
            C::from_gray(77)
        } else if side == step {
            BLUE
        } else {
            DIM
        };
        p.add(egui::Shape::convex_polygon(
            vec![
                anchor + vec2(3.3 * dx, 0.) * z,
                anchor + vec2(-2.7 * dx, 4.) * z,
                anchor + vec2(-2.7 * dx, -4.) * z,
            ],
            color,
            egui::Stroke::NONE,
        ));
    }
}
