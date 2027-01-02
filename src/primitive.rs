//! LiteGraph 的 PrimitiveNode 是由下游控件决定类型的前端节点。
//! 目录里没有这个类。保存原版位置数组和具名表，执行时只把首项送进目标参数。
use crate::{graph::*, prompt};
use anyhow::{Context, Result, ensure};
use serde_json::{Value as V, json};
use std::collections::{HashMap, HashSet};

pub const CLASS: &str = "PrimitiveNode";
const POLICY: &str = "control_after_generate";
const FILTER: &str = "control_filter_list";
const REPLACE: &str = "Run widget replace on values";

/// 大多数控件在独立节点里改名为 value。部分原版组件（例如下拉列表和种子）
/// 保留输入名，以具名表中实际保存的键为准，不能依赖 JSON 字典顺序。
pub fn names(n: &V) -> Vec<String> {
    let input = text(&n["outputs"][0]["widget"]["name"]);
    let name = if !input.is_empty() && n["widgets_values_named"].get(input).is_some() {
        input
    } else {
        "value"
    };
    [name, POLICY, FILTER]
        .iter()
        .take(list(&n["widgets_values"]).len())
        .map(|s| s.to_string())
        .collect()
}

struct Target {
    idx: usize,
    field: String,
    slot: usize,
    spec: V,
    kind: String,
}

fn target(g: &V, idx: usize, port: usize, catalog: &V) -> Result<Target> {
    let n = &g["nodes"][idx];
    let p = &n["inputs"][port];
    let field = p["widget"]["name"]
        .as_str()
        .context("请选择普通控件的输入端口")?;
    let meta = crate::controls::editor_meta(n, catalog);
    ensure!(
        !crate::dynamic::enabled(meta) && n["type"] != CLASS,
        "动态分支不能直接提取为参数"
    );
    let keys = prompt::names(n, meta);
    let mut fields = keys.iter().enumerate().filter(|(_, k)| *k == field);
    let (slot, _) = fields.next().context("无法确定参数位置，请连接后端")?;
    ensure!(
        fields.next().is_none() && !matches!(field, POLICY | FILTER),
        "控件名称不唯一或为前端策略"
    );
    let raw = prompt::spec(meta, field);
    let kind = text(&p["type"]);
    ensure!(
        matches!(kind, "INT" | "FLOAT" | "STRING" | "BOOLEAN" | "COMBO"),
        "此端口不支持独立参数"
    );
    // 离线时沿用已核对的内置步长，未知插件只采用保存的标量种类。
    // 不为枚举编造可选项。重新连接后重读目录。
    let spec = if raw.is_null() && meta.is_null() {
        crate::canvas::numbers::OFFLINE[text(&n["type"])]
            .get(field)
            .cloned()
            .unwrap_or_else(|| json!([kind, {}]))
    } else {
        raw.clone()
    };
    ensure!(
        prompt::widget(&spec)
            && (spec[0] == kind || (spec[0].is_array() && kind == "COMBO"))
            && ![
                "hidden",
                "read_only",
                "disabled",
                "multi_select",
                "multiselect",
                "multiple"
            ]
            .iter()
            .any(|k| spec[1][*k] == true),
        "控件与目录类型不符或无法单独编辑"
    );
    let value = prompt::value(&n["widgets_values"], slot, field);
    ensure!(valid(kind, &value), "参数值缺失或不是普通标量");
    Ok(Target {
        idx,
        field: field.to_owned(),
        slot,
        spec,
        kind: kind.to_owned(),
    })
}

pub(crate) fn valid(kind: &str, v: &V) -> bool {
    match kind {
        "INT" => v.as_f64().is_some_and(|x| x.fract() == 0.),
        "FLOAT" => v.is_number(),
        "BOOLEAN" => v.is_boolean(),
        "STRING" => v.is_string(),
        "COMBO" => v.is_string() || v.is_number() || v.is_boolean(),
        _ => false,
    }
}

/// 只沿本图的旧式 Reroute 透传。它的 widget 是线型提示，不是可写控件。
/// 先检查完整的分支和反向引用，不能因一条坏边而只改写部分消费者。
fn targets(g: &V, n: &V, catalog: &V) -> Result<Vec<Target>> {
    let nodes = list(&g["nodes"]);
    let mut ids = HashMap::new();
    for (idx, node) in nodes.iter().enumerate() {
        ensure!(ids.insert(&node["id"], idx).is_none(), "参数节点编号重复");
    }
    let root = *ids.get(&n["id"]).context("缺少独立参数节点")?;
    let mut outgoing: HashMap<&V, Vec<&V>> = HashMap::new();
    for edge in list(&g["links"]) {
        outgoing.entry(slot(edge, 1)).or_default().push(edge);
    }
    let mut stack = vec![(root, 0)];
    let mut visited = HashSet::new();
    let mut edges = HashSet::new();
    let mut inputs = HashSet::new();
    let mut fields = HashSet::new();
    let mut result = vec![];
    while let Some((source, depth)) = stack.pop() {
        let node = &nodes[source];
        ensure!(
            depth < 128 && visited.insert(&node["id"]),
            "参数分线过深或存在循环"
        );
        let links = outgoing.remove(&node["id"]).unwrap_or_default();
        let saved = &node["outputs"][0]["links"];
        ensure!(saved.is_array() || saved.is_null(), "参数输出引用无效");
        let saved = list(saved);
        let mut refs: HashSet<_> = saved.iter().collect();
        ensure!(
            refs.len() == saved.len() && refs.len() == links.len(),
            "参数输出引用不一致"
        );
        for edge in links {
            let id = slot(edge, 0);
            let dst = slot(edge, 3);
            let idx = *ids.get(dst).context("缺少目标节点")?;
            let input = port(edge, 4)?;
            let consumer = &nodes[idx];
            ensure!(
                (id.is_string() || id.is_number())
                    && slot(edge, 2) == 0
                    && refs.remove(id)
                    && edges.insert(id)
                    && inputs.insert((dst, slot(edge, 4)))
                    && &consumer["inputs"][input]["link"] == id,
                "参数连线不一致"
            );
            if consumer["type"] == legacy::CLASS {
                ensure!(
                    legacy::standard(consumer) && input == 0 && consumer["mode"] != 2,
                    "参数分线节点已禁用或端口不唯一"
                );
                stack.push((idx, depth + 1));
                continue;
            }
            let t = target(g, idx, input, catalog)?;
            ensure!(fields.insert((idx, t.slot)), "同一控件有多个参数来源");
            result.push(t);
        }
    }
    // 无关节点的旧输出引用不妨碍编辑，但另一条边不能复用本支路的编号或输入。
    for edge in outgoing.values().flatten() {
        ensure!(
            !edges.contains(slot(edge, 0)) && !inputs.contains(&(slot(edge, 3), slot(edge, 4))),
            "参数连线编号重复或输入存在多个来源"
        );
    }
    if let Some(first) = result.first() {
        let kind = first.kind.as_str();
        ensure!(result.iter().all(|t| t.kind == kind), "参数端口类型不一致");
        for id in visited {
            let source = &nodes[ids[id]];
            ensure!(
                compatible(text(&source["outputs"][0]["type"]), kind)
                    && (source["type"] == CLASS
                        || compatible(text(&source["inputs"][0]["type"]), kind)),
                "参数分线类型不兼容"
            );
        }
    }
    Ok(result)
}

/// 多路共用时，数字使用共同范围，列表仅保留所有目标都接受的值。
/// 离线未知的选项表不参与求交，连接后端后按当前目录重新校验。
fn merged(ts: &[Target]) -> Result<V> {
    let first = ts.first().context("参数还没有连接控件")?;
    let mut s = first.spec.clone();
    if first.kind == "COMBO" {
        let mut sets = ts
            .iter()
            .map(|t| prompt::options(&t.spec))
            .filter(|a| !a.is_empty());
        if let Some(initial) = sets.next() {
            let mut items = initial.to_vec();
            for set in sets {
                items.retain(|v| set.contains(v));
            }
            ensure!(!items.is_empty(), "下拉列表没有共同选项");
            s = json!(["COMBO",{"options":items}]);
        }
    } else if matches!(first.kind.as_str(), "INT" | "FLOAT") {
        for t in &ts[1..] {
            for (k, lower) in [("min", true), ("max", false), ("step", true)] {
                if let Some(x) = t.spec[1][k].as_f64()
                    && s[1][k]
                        .as_f64()
                        .is_none_or(|v| if lower { x > v } else { x < v })
                {
                    if list(&s).len() == 1 {
                        s.as_array_mut().unwrap().push(json!({}));
                    }
                    s[1][k] = t.spec[1][k].clone();
                }
            }
        }
        if let (Some(min), Some(max)) = (s[1]["min"].as_f64(), s[1]["max"].as_f64()) {
            ensure!(min <= max, "参数范围没有交集");
        }
    }
    Ok(s)
}

/// 元数据仅供弹窗、箭头和属性检查使用。原版保存文件不能带上本机目录中的模型清单。
pub fn meta(g: &V, n: &V, catalog: &V) -> Option<V> {
    if n["type"] != CLASS {
        return None;
    }
    let key = names(n).into_iter().next()?;
    let spec = merged(&targets(g, n, catalog).ok()?).ok()?;
    let mut m = json!({"input":{"required":{(key):spec}}});
    if n["outputs"][0]["type"] == "COMBO" {
        m["input"]["required"][POLICY] = json!([[
            "fixed",
            "increment",
            "decrement",
            "randomize",
            "increment-wrap"
        ]]);
    }
    Some(m)
}

/// 空节点通过搜索器创建。只有拖到可识别的控件后才决定其输出类型。
pub fn empty(pos: [f32; 2]) -> V {
    json!({"type":CLASS,"pos":pos,"size":[210,82],"flags":{},"mode":0,"inputs":[],
        "outputs":[{"type":"*","name":"connect to widget input","links":[]}],
        "properties":{(REPLACE):false},"widgets_values":[],"widgets_values_named":{}})
}

fn initialize(g: &V, t: &Target) -> V {
    let source = &g["nodes"][t.idx];
    let v = prompt::value(&source["widgets_values"], t.slot, &t.field);
    let mut values = vec![v];
    let opt = &t.spec[1]["control_after_generate"];
    let combo = t.kind == "COMBO";
    let seed = matches!(t.field.as_str(), "seed" | "noise_seed");
    if matches!(t.kind.as_str(), "INT" | "FLOAT" | "COMBO") {
        let policy = opt.as_str().unwrap_or(if opt == true || seed {
            "randomize"
        } else {
            "fixed"
        });
        values.push(json!(policy));
        if combo {
            values.push(json!(""));
        }
    }
    let name = if seed { t.field.as_str() } else { "value" };
    let mut node = json!({"type":CLASS,"flags":{},"mode":0,"inputs":[],"title":t.field,
        "outputs":[{"name":t.kind,"type":t.kind,"widget":{"name":t.field},"links":[]}],
        "properties":{(REPLACE):false},"widgets_values":values,"widgets_values_named":{(name):values[0]}});
    prompt::sync_fields(
        &mut node,
        &[name.into(), POLICY.into(), FILTER.into()][..values.len()],
    );
    node
}

/// 只从空闲输入创建。先完成副本上全部修改，防止误双击时覆盖用户接好的线。
pub fn extract(g: &V, idx: usize, port: usize, catalog: &V) -> Result<(V, usize)> {
    // 旁路节点按已连接输入寻找同类型的透传来源。给空控件接入新参数
    // 可能抢占原有的透传路径，即使参数数值与旧值相同也会改变执行结果。
    ensure!(
        g["nodes"][idx]["mode"] != 4,
        "请先解除节点旁路再提取共用参数"
    );
    let t = target(g, idx, port, catalog)?;
    ensure!(
        g["nodes"][idx]["inputs"][port]["link"].is_null(),
        "输入已连接"
    );
    let mut n = initialize(g, &t);
    let [x, y] = pair(&g["nodes"][idx]["pos"]);
    let h = match t.kind.as_str() {
        "BOOLEAN" => 60.,
        "STRING" => 88.,
        "COMBO" => 106.,
        _ => 82.,
    };
    // 新节点整体放在目标左侧。按已有节点下边界跳过重叠区，坐标异常时仍有界退出。
    let left = x - 240.;
    let mut top = y;
    let mut occupied: Vec<_> = list(&g["nodes"])
        .iter()
        .filter_map(|other| {
            let [x, y] = pair(&other["pos"]);
            let [w, h] = pair(&other["size"]);
            (left < x + w + 8. && left + 218. > x).then_some((y, y + h + 38.))
        })
        .collect();
    occupied.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (y, bottom) in occupied {
        if top < bottom && top + h + 38. > y {
            top = bottom;
        }
    }
    ensure!(left.is_finite() && top.is_finite(), "节点位置异常");
    n["pos"] = json!([left, top]);
    n["size"] = json!([210, h as i32]);
    let mut next = g.clone();
    let id = insert(&mut next, n)?;
    connect(&mut next, (id, 0), (idx, port))?;
    Ok((next, id))
}

/// 修改前检查所有目的端，避免多路共享只更新了一半。断线后下游保留最后一次值。
pub fn write(g: &mut V, idx: usize, n: V, catalog: &V) -> Result<()> {
    ensure!(
        n["type"] == CLASS && n["id"] == g["nodes"][idx]["id"],
        "独立参数来源已变化"
    );
    let ts = targets(g, &n, catalog)?;
    let spec = merged(&ts)?;
    apply(g, idx, n, &ts, &spec)
}

/// 接线和推进已解析过目标，写回时复用同一份检查结果。
fn apply(g: &mut V, idx: usize, mut n: V, ts: &[Target], spec: &V) -> Result<()> {
    ensure!(
        n["properties"][REPLACE] != true,
        "带变量替换的独立参数请在原版编辑"
    );
    ensure!(n["outputs"][0]["type"] == ts[0].kind, "参数端口类型不一致");
    let value = &n["widgets_values"][0];
    ensure!(valid(&ts[0].kind, value), "无效的独立参数值");
    if let Some(x) = value.as_f64() {
        ensure!(
            spec[1]["min"].as_f64().is_none_or(|m| x >= m)
                && spec[1]["max"].as_f64().is_none_or(|m| x <= m),
            "数值不在所有下游的共同范围内"
        );
    }
    let opts = prompt::options(spec);
    ensure!(
        opts.is_empty() || opts.contains(value),
        "请选择各下游共有的选项"
    );
    for t in ts {
        let dst = &mut g["nodes"][t.idx];
        if dst["widgets_values"].is_object() {
            dst["widgets_values"][&t.field] = value.clone();
        } else {
            dst["widgets_values"][t.slot] = value.clone();
        }
        if dst["widgets_values_named"].is_object() {
            dst["widgets_values_named"][&t.field] = value.clone();
        }
    }
    prompt::sync_named(&mut n, &V::Null);
    g["nodes"][idx] = n;
    Ok(())
}

/// 最后一个使用者断开后，原版恢复通配端口。只处理刚断开的节点，不整理未编辑的旧文件。
pub fn after_links(g: &mut V, old: &V) {
    for n in g["nodes"].as_array_mut().into_iter().flatten() {
        if n["type"] == CLASS
            && list(&n["outputs"][0]["links"]).is_empty()
            && list(&old["nodes"]).iter().any(|v| {
                v["id"] == n["id"]
                    && v["type"] == CLASS
                    && !list(&v["outputs"][0]["links"]).is_empty()
            })
        {
            let o = &mut n["outputs"][0];
            o["type"] = json!("*");
            o["name"] = json!("connect to widget input");
            if let Some(m) = o.as_object_mut() {
                m.remove("widget");
            }
            n["widgets_values"] = json!([]);
            if n["widgets_values_named"].is_object() {
                n["widgets_values_named"] = json!({});
            }
        }
    }
}

/// 从分线末端继续接线时，也要同步原来的独立参数。普通节点、子图边界到此为止。
fn upstream(g: &V, (from, mut output): Endpoint) -> Result<Option<usize>> {
    let Some(mut idx) = from else { return Ok(None) };
    let mut seen = HashSet::new();
    while g["nodes"][idx]["type"] == legacy::CLASS {
        ensure!(seen.len() < 128 && seen.insert(idx), "分线过深或存在循环");
        let node = &g["nodes"][idx];
        ensure!(legacy::standard(node) && output == 0, "分线端口无效");
        let link = &node["inputs"][0]["link"];
        let mut matches = list(&g["links"])
            .iter()
            .filter(|e| slot(e, 3) == &node["id"] || (!link.is_null() && slot(e, 0) == link));
        if link.is_null() {
            ensure!(matches.next().is_none(), "分线输入缺少连线引用");
            return Ok(None);
        }
        let edge = matches.next().context("分线输入缺少连线")?;
        ensure!(
            matches.next().is_none()
                && slot(edge, 0) == link
                && slot(edge, 3) == &node["id"]
                && slot(edge, 4) == 0,
            "分线输入编号或来源不唯一"
        );
        let src = slot(edge, 1);
        output = port(edge, 2)?;
        if !src.is_null() && src == &g["inputNode"]["id"] {
            return Ok(None);
        }
        let mut parents = list(&g["nodes"])
            .iter()
            .enumerate()
            .filter(|(_, n)| &n["id"] == src);
        let (parent, _) = parents.next().context("缺少分线来源节点")?;
        ensure!(
            parents.next().is_none()
                && output_links(g, (Some(parent), output))
                    .iter()
                    .filter(|&id| id == link)
                    .count()
                    == 1,
            "分线来源端口或引用不唯一"
        );
        idx = parent;
    }
    if g["nodes"][idx]["type"] != CLASS {
        return Ok(None);
    }
    ensure!(output == 0, "独立参数输出端口无效");
    Ok(Some(idx))
}

/// 空参数节点再次接线时从真实目标继承值和类型。已初始化的参数保留原值并同步给新目标。
/// 调用方传入画布副本，检查失败则丢弃本次接线。
pub fn attach(g: &mut V, a: Endpoint, b: Endpoint, catalog: &V) -> Result<()> {
    let Some(i) = upstream(g, a)? else {
        return wire(g, a, b);
    };
    wire(g, a, b)?;
    let ts = targets(g, &g["nodes"][i], catalog)?;
    // 先接分线、后接控件时允许暂时没有消费者，不猜测类型或新值。
    let Some(t) = ts.first() else { return Ok(()) };
    let spec = merged(&ts)?;
    if g["nodes"][i]["outputs"][0]["type"] == "*" {
        let mut fresh = initialize(g, t);
        ensure!(
            ts.iter().all(|dst| {
                prompt::value(&g["nodes"][dst.idx]["widgets_values"], dst.slot, &dst.field)
                    == fresh["widgets_values"][0]
            }),
            "多个下游初始值不同，请先连接一个控件"
        );
        fresh["outputs"][0]["links"] = g["nodes"][i]["outputs"][0]["links"].take();
        for k in ["outputs", "widgets_values", "widgets_values_named"] {
            g["nodes"][i][k] = fresh[k].take();
        }
        let id = g["nodes"][i]["id"].clone();
        for edge in g["links"].as_array_mut().unwrap() {
            if slot(edge, 1) == &id {
                set_slot(edge, 5, json!(t.kind));
            }
        }
    }
    apply(g, i, g["nodes"][i].clone(), &ts, &spec)
}

/// 复用原版排队后的值控制规则。独立数值到边界停住，列表可用
/// increment-wrap 循环。只使用本地已有选项，不为推进参数发出网络请求。
fn next(n: &V, spec: &V) -> Option<V> {
    let v = &n["widgets_values"];
    let mode = text(&v[1]);
    if n["outputs"][0]["type"] == "COMBO" {
        let filter = text(&v[2]).to_lowercase();
        if filter.starts_with('/') && filter.ends_with('/') {
            return None;
        }
        let opts: Vec<_> = prompt::options(spec)
            .iter()
            .filter(|o| (o.is_string() || o.is_number()) && key(o).to_lowercase().contains(&filter))
            .collect();
        let len = opts.len();
        if len == 0 {
            return None;
        }
        let pos = opts.iter().position(|o| **o == v[0]);
        let idx = match mode {
            "increment" => pos.map_or(0, |i| (i + 1).min(len - 1)),
            "increment-wrap" => pos.map_or(0, |i| (i + 1) % len),
            "decrement" => pos.unwrap_or(0).saturating_sub(1),
            "randomize" => rand::random_range(0..len),
            _ => return None,
        };
        return Some(opts[idx].clone());
    }
    let opt = &spec[1];
    let limit = (1u64 << 50) as f64;
    let lo = opt["min"].as_f64().unwrap_or(0.).max(-limit);
    let hi = opt["max"].as_f64().unwrap_or(1.).min(limit);
    let step = opt["step"].as_f64().unwrap_or(1.);
    if step <= 0. || lo > hi {
        return None;
    }
    let current = v[0].as_f64()?;
    let number = match mode {
        "increment" | "increment-wrap" => current + step,
        "decrement" => current - step,
        "randomize" => (rand::random::<f64>() * ((hi - lo) / step)).floor() * step + lo,
        _ => return None,
    }
    .clamp(lo, hi);
    Some(if n["outputs"][0]["type"] == "INT" {
        json!(number as i64)
    } else {
        json!(number)
    })
}

/// 虚拟节点不会出现在 API 的节点 ID 集合里，分支执行时用真实消费者判断是否参与。
/// 同一参数连到多个本次输出也只推进一次，停用的消费者不触发推进。
pub fn advance(g: &mut V, catalog: &V, active: impl Fn(usize, &V) -> bool) -> bool {
    let mut changed = false;
    for i in 0..list(&g["nodes"]).len() {
        let n = &g["nodes"][i];
        if n["type"] != CLASS
            || matches!(text(&n["widgets_values"][1]), "" | "fixed")
            || matches!(n["mode"].as_u64(), Some(2 | 4))
        {
            continue;
        }
        let Ok(ts) = targets(g, n, catalog) else {
            continue;
        };
        if !ts.iter().any(|t| active(t.idx, &g["nodes"][t.idx])) {
            continue;
        }
        if let Ok(spec) = merged(&ts)
            && let Some(value) = next(n, &spec)
            && value != n["widgets_values"][0]
        {
            let mut patch = n.clone();
            patch["widgets_values"][0] = value;
            changed |= apply(g, i, patch, &ts, &spec).is_ok();
        }
    }
    changed
}
