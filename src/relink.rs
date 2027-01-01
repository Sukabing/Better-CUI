//! 连线手势的方向和单次提交。预览、拖线搜索、最终写入共用相同的固定端。
//! 挪动已有边时按原版重新编号，同步迁移共享分线点和插件记录的连线样式。
use crate::{
    graph::*,
    routes::{self, Piece},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value as V, json};
use std::collections::HashMap;

/// 所有下标只在当前图内有效，图发生编辑后不再复用。
#[derive(Clone, Copy)]
pub enum LinkStart {
    Output(Endpoint),
    Input(Endpoint),
    Branch(Piece, bool),
    /// 从已连通分线点的左手柄换源，固定经过该点的下游，绝不迁移无关支路。
    Upstream(u64),
    MoveInput(Endpoint),
    MoveOutput(Endpoint),
    /// 真实悬空边编号、固定端、固定端是否为输出。
    Floating(u64, Endpoint, bool),
}

impl LinkStart {
    /// true 表示放手时需要一个输出。Shift 换上游时，所有下游输入都保持固定。
    pub fn want_output(self) -> bool {
        matches!(
            self,
            Self::Input(_) | Self::MoveOutput(_) | Self::Upstream(_) | Self::Floating(_, _, false)
        )
    }
    pub fn can_park(self, g: &V) -> bool {
        match self {
            Self::Input(e @ (Some(_), _)) => input_link(g, e).is_null(),
            Self::Output((Some(_), _)) | Self::Floating(..) => true,
            Self::Branch(seg, _) => routes::origin(g, seg).is_ok_and(|(idx, _)| idx.is_some()),
            _ => false,
        }
    }
    pub fn fixed(self, g: &V) -> Result<Vec<Endpoint>> {
        Ok(match self {
            Self::Input(e) | Self::Output(e) | Self::Floating(_, e, _) => vec![e],
            Self::Branch(seg, _) => vec![routes::origin(g, seg)?],
            Self::Upstream(id) => routes::upstream::targets(g, id)?,
            Self::MoveInput(e) => {
                let id = input_link(g, e);
                let edge = list(&g["links"])
                    .iter()
                    .position(|l| slot(l, 0) == id)
                    .context("输入引用的连线不存在")?;
                vec![routes::origin(g, Piece { edge, end: None })?]
            }
            Self::MoveOutput(e) => {
                // 多分支只扫描一次节点和边表，保持输出端 links 中的顺序。
                let nodes: HashMap<_, _> = list(&g["nodes"])
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (&n["id"], i))
                    .collect();
                let links: HashMap<_, _> =
                    list(&g["links"]).iter().map(|l| (slot(l, 0), l)).collect();
                let mut targets = vec![];
                for id in output_links(g, e) {
                    let l = links.get(id).context("输出引用的连线不存在")?;
                    let dst = slot(l, 3);
                    let node = if dst == &g["outputNode"]["id"] {
                        None
                    } else {
                        Some(*nodes.get(dst).context("找不到下游节点")?)
                    };
                    targets.push((node, port(l, 4)?));
                }
                ensure!(!targets.is_empty(), "该端口没有可移动的连线");
                targets
            }
        })
    }

    /// 仅在副本上调用。返回 false 表示落回原位，不消耗历史记录。
    pub fn apply(self, g: &mut V, end: Endpoint) -> Result<bool> {
        match self {
            Self::Floating(id, ..) => routes::floating::finish(g, id, end, None)?,
            Self::Upstream(id) => return routes::upstream::replace(g, id, end),
            Self::Input(dst) => wire(g, end, dst)?,
            Self::Output(src) => wire(g, src, end)?,
            Self::Branch(seg, include) => routes::branch(g, seg, include, end)?,
            Self::MoveInput(old) | Self::MoveOutput(old) => {
                if old == end {
                    return Ok(false);
                }
                // 改线依赖三处索引都有效。不能在缺失或重复反向引用时只迁走一部分。
                verify_links(g)?;
                let out = self.want_output();
                let fixed = self.fixed(g)?;
                let p = endpoint_port(g, end, out);
                let node = endpoint_id(g, end, out).clone();
                ensure!(p.is_object() && !node.is_null(), "无效的改线端口");
                let ty = p["type"].clone();
                for &other in &fixed {
                    ensure!(end.0.is_none() || end.0 != other.0, "不能连接到自身");
                    let (from, to) = if out { (end, other) } else { (other, end) };
                    legacy::check_cycle(g, from, to)?;
                    let q = endpoint_port(g, other, !out);
                    ensure!(
                        q.is_object() && compatible(text(&q["type"]), text(&ty)),
                        "端口无法兼容全部连线"
                    );
                }
                let ids = if out {
                    output_links(g, old).to_vec()
                } else {
                    vec![input_link(g, old).clone()]
                };
                let first = reserve_ids(g, false, ids.len())?;
                if out {
                    move_output(g, old, end, node, ty, &fixed)?;
                } else {
                    move_input(
                        g,
                        old,
                        end,
                        node,
                        endpoint_port(g, fixed[0], true)["type"].clone(),
                    )?;
                }
                renew_links(g, &ids, first)?;
                verify_links(g)?;
                if routes::present(g) {
                    routes::Routes::read(g)?;
                }
            }
        }
        Ok(true)
    }
}

/// 从连线表更新上下游时不用重建路径。占用目标输入的另一条边需要正常删除，
/// 它可能与正在移动的边共用分线点，因此删除后再按 ID 定位。
fn move_input(g: &mut V, old: Endpoint, end: Endpoint, node: V, ty: V) -> Result<()> {
    let id = input_link(g, old).clone();
    let displaced = input_link(g, end).clone();
    disconnect(g, &displaced);
    if let (Some(i), s) = old {
        detach_node_input(&mut g["nodes"][i], s);
        if let Some(out) = loop_ports::output(&g["nodes"][i], s) {
            loop_ports::propagate(g, i, out, &serde_json::json!("*"));
        }
    } else {
        g["outputs"][old.1]["linkIds"] = json!([]);
    }
    let l = g["links"]
        .as_array_mut()
        .context("缺少连线表")?
        .iter_mut()
        .find(|l| slot(l, 0) == &id)
        .context("连线已移除")?;
    set_slot(l, 3, node);
    set_slot(l, 4, json!(end.1));
    if let (Some(idx), slot) = end {
        loop_ports::check(g, idx, slot, &ty)?;
        match_switch::check(&g["nodes"][idx], slot, &ty)?;
        branch::check(&g["nodes"][idx], slot, &ty)?;
    }
    attach_input(g, end, id, ty);
    Ok(())
}

fn output_refs(g: &mut V, (idx, s): Endpoint) -> &mut V {
    match idx {
        Some(i) => &mut g["nodes"][i]["outputs"][s]["links"],
        None => &mut g["inputs"][s]["linkIds"],
    }
}

/// 新上游可能已有分支。先保留其原顺序，再接上被迁移的整批分支。
fn move_output(
    g: &mut V,
    old: Endpoint,
    end: Endpoint,
    node: V,
    ty: V,
    targets: &[Endpoint],
) -> Result<()> {
    let ids = output_links(g, old).to_vec();
    let old_node = endpoint_id(g, old, true).clone();
    // 尚未接入上游的 Reroute 输出本身仍为通配，边类型采用各自的具体下游类型。
    let route = ty == "*"
        && end
            .0
            .is_some_and(|i| g["nodes"][i]["type"] == legacy::CLASS);
    let types: HashMap<_, _> = ids
        .iter()
        .zip(targets)
        .map(|(id, &dst)| {
            (
                id,
                if route {
                    endpoint_port(g, dst, false)["type"].clone()
                } else {
                    ty.clone()
                },
            )
        })
        .collect();
    move_shared_tips(g, &types, end, &node)?;
    let mut combined = output_links(g, end).to_vec();
    combined.extend_from_slice(&ids);
    *output_refs(g, old) = json!([]);
    *output_refs(g, end) = V::Array(combined);
    for l in g["links"].as_array_mut().context("缺少连线表")? {
        if slot(l, 1) == &old_node && port(l, 2)? == old.1 {
            set_slot(l, 1, node.clone());
            set_slot(l, 2, json!(end.1));
            let kind = types.get(slot(l, 0)).context("输出缺少连线引用")?.clone();
            set_slot(l, 5, kind);
        }
    }
    for (&dst, id) in targets.iter().zip(&ids) {
        let ty = &types[id];
        if let (Some(idx), slot) = dst {
            loop_ports::check(g, idx, slot, ty)?;
            match_switch::check(&g["nodes"][idx], slot, ty)?;
            branch::check(&g["nodes"][idx], slot, ty)?;
        }
        attach_input(g, dst, id.clone(), ty.clone());
    }
    Ok(())
}

/// 共享路径必定共用根点。移走整组输出时，同根悬空分支也要换源，
/// 而从同一端口独立拉出的线头不能跟着搬走。保留分线点和悬空边自己的编号。
fn move_shared_tips(g: &mut V, types: &HashMap<&V, V>, end: Endpoint, node: &V) -> Result<()> {
    if list(&g["floatingLinks"]).is_empty() {
        return Ok(());
    }
    let routes = routes::Routes::read(g)?;
    let mut roots = HashMap::new();
    for (edge, path) in list(&g["links"]).iter().zip(&routes.paths) {
        if let Some(root) = path.first()
            && let Some(kind) = types.get(slot(edge, 0))
            && let Some(prior) = roots.insert(root, kind)
        {
            ensure!(prior == kind, "共享分线点的目标类型冲突");
        }
    }
    let tips = g["floatingLinks"].as_array_mut().context("无效悬空边表")?;
    for (wire, path) in tips.iter_mut().zip(routes.floating) {
        if let Some(kind) = path.path.first().and_then(|root| roots.get(root)) {
            ensure!(
                end.0.is_some() && path.out(),
                "子图边界不能作为悬空线的固定端"
            );
            wire["origin_id"] = node.clone();
            wire["origin_slot"] = json!(end.1);
            wire["type"] = (*kind).clone();
        }
    }
    Ok(())
}

/// 按输出端 links 的次序追加重接的边。不能先断开再创建，否则会丢失
/// v0.4 的共享分线点、额外字段和 v1 对象上的 parentId。只在副本上调用。
fn renew_links(g: &mut V, ids: &[V], first: u64) -> Result<()> {
    let indices: HashMap<_, _> = ids.iter().enumerate().map(|(i, id)| (key(id), i)).collect();
    let mut renewed = vec![V::Null; ids.len()];
    let links = g["links"].as_array_mut().context("缺少连线表")?;
    links.retain_mut(|edge| {
        let Some(&i) = indices.get(&key(slot(edge, 0))) else {
            return true;
        };
        set_slot(edge, 0, json!(first + i as u64));
        renewed[i] = edge.take();
        false
    });
    ensure!(renewed.iter().all(|v| !v.is_null()), "移线时丢失边");
    links.extend(renewed);

    fn array<'a>(v: &'a mut V, name: &str) -> impl Iterator<Item = &'a mut V> {
        v.get_mut(name)
            .and_then(V::as_array_mut)
            .into_iter()
            .flatten()
    }
    let patch = |id: &mut V| {
        if !id.is_null()
            && let Some(&i) = indices.get(&key(id))
        {
            *id = json!(first + i as u64);
        }
    };
    for node in array(g, "nodes") {
        for p in array(node, "inputs") {
            if let Some(id) = p.get_mut("link") {
                patch(id);
            }
        }
        for p in array(node, "outputs") {
            array(p, "links").for_each(patch);
        }
    }
    for name in ["inputs", "outputs", "reroutes"] {
        for p in array(g, name) {
            array(p, "linkIds").for_each(patch);
        }
    }
    if let Some(extra) = g.get_mut("extra") {
        for p in array(extra, "reroutes") {
            array(p, "linkIds").for_each(patch);
        }
        for ext in array(extra, "linkExtensions") {
            if let Some(id) = ext.get_mut("id") {
                patch(id);
            }
        }
        if let Some(table) = extra.get_mut("linkPresentation").and_then(V::as_object_mut) {
            for (i, id) in ids.iter().enumerate() {
                let new = (first + i as u64).to_string();
                ensure!(!table.contains_key(&new), "新连线编号已有样式记录");
                if let Some(style) = table.remove(&key(id)) {
                    table.insert(new, style);
                }
            }
        }
    }
    Ok(())
}
