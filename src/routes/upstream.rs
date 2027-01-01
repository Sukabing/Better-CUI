//! 从已连通的分线点更换上游。分线点之前的支路仍由原输出驱动，
//! 只有经过该点的下游和共用这段路径的悬空线随新上游移动。
use super::*;

/// 指针移动时只读反向索引。提交时另做完整校验，避免每帧展开所有路径。
pub(crate) fn targets(g: &V, id: u64) -> Result<Vec<Endpoint>> {
    let point = list(&table(g)["reroutes"])
        .iter()
        .find(|p| p["id"] == id)
        .context("分线点已不存在")?;
    let edges: HashMap<_, _> = list(&g["links"]).iter().map(|l| (slot(l, 0), l)).collect();
    let nodes: HashMap<_, _> = list(&g["nodes"])
        .iter()
        .enumerate()
        .map(|(i, n)| (&n["id"], i))
        .collect();
    let ids = list(&point["linkIds"]);
    if ids.is_empty() {
        // 悬空线不写入 linkIds。只在命中纯悬空点时解析 parentId 树，
        // 不能把首条下游的类型当成所有其它输入的类型。
        let mut targets = vec![];
        for f in Routes::read(g)?.floating {
            if !f.out() && f.path.contains(&id) {
                targets.push(f.start(g)?.fixed(g)?[0]);
            }
        }
        ensure!(!targets.is_empty(), "分线点没有已连接的下游");
        return Ok(targets);
    }
    ids.iter()
        .map(|key| {
            let edge = edges.get(key).context("分线点引用的连线已移除")?;
            let target = slot(edge, 3);
            let index = if target == &g["outputNode"]["id"] {
                None
            } else {
                Some(*nodes.get(target).context("下游节点不存在")?)
            };
            Ok((index, port(edge, 4)?))
        })
        .collect()
}

/// 在调用方的图副本中执行。任一目标不兼容就拒绝整个操作，避免留下半组连线。
/// 新边号按原分线点的 linkIds 顺序分配，v0.4 的附加属性也随新边号迁移。
pub(crate) fn replace(g: &mut V, id: u64, source: Endpoint) -> Result<bool> {
    verify_links(g)?;
    let mut routes = Routes::read(g)?;
    if routes
        .floating
        .iter()
        .any(|f| !f.out() && f.path.contains(&id))
    {
        floating::connect_inputs(g, routes, id, source)?;
        return Ok(true);
    }
    let ends = targets(g, id)?;
    let src = endpoint_id(g, source, true).clone();
    let kind = endpoint_port(g, source, true)["type"].clone();
    ensure!(!src.is_null() && !kind.is_null(), "找不到新上游");
    let first = input_link(g, ends[0]);
    let edge = list(&g["links"])
        .iter()
        .position(|l| slot(l, 0) == first)
        .context("分线点引用的连线不存在")?;
    let old = origin(
        g,
        Piece {
            edge,
            end: Some(id),
        },
    )?;
    let path = &routes.paths[edge];
    let cut = path
        .iter()
        .position(|&p| p == id)
        .context("分线点已不在路径中")?;
    if cut == 0 && source == old {
        return Ok(false);
    }
    let prefix = path[..cut].to_vec();
    let old_src = endpoint_id(g, old, true).clone();
    let old_type = slot(&g["links"][edge], 5).clone();
    let mut paths: HashMap<_, _> = list(&g["links"])
        .iter()
        .zip(routes.paths)
        .map(|(l, path)| (key(slot(l, 0)), (l.clone(), path)))
        .collect();
    let mut extensions = list(&g["extra"]["linkExtensions"]).to_vec();
    let mut renames = HashMap::new();
    for end in ends {
        let prior = key(input_link(g, end));
        let (mut saved, mut path) = paths.remove(&prior).context("下游接线已改变")?;
        ensure!(path.get(cut) == Some(&id), "分线点路径与接线不一致");
        path.drain(..cut);
        wire(g, source, end)?;
        let new = g["links"]
            .as_array_mut()
            .and_then(|v| v.last_mut())
            .context("新连线创建失败")?;
        for column in [0, 1, 2, 5] {
            set_slot(&mut saved, column, slot(new, column).clone());
        }
        *new = saved;
        renames.insert(prior, slot(new, 0).clone());
        paths.insert(key(slot(new, 0)), (V::Null, path));
    }
    if !modern(g) && !extensions.is_empty() {
        for ext in &mut extensions {
            if let Some(new) = renames.get(&key(&ext["id"])) {
                ext["id"] = new.clone();
            }
        }
        g["extra"]["linkExtensions"] = V::Array(extensions);
    }
    routes.paths = list(&g["links"])
        .iter()
        .map(|l| {
            paths
                .remove(&key(slot(l, 0)))
                .map(|(_, p)| p)
                .context("改线期间下游拓扑改变")
        })
        .collect::<Result<_>>()?;
    ensure!(paths.is_empty(), "改线期间有其他连接被移除");

    for loose in &mut routes.floating {
        if loose.path.get(cut) != Some(&id) {
            continue;
        }
        ensure!(
            source.0.is_some() && loose.out(),
            "子图边界不能作为悬空线的固定端"
        );
        loose.path.drain(..cut);
        loose.link["origin_id"] = src.clone();
        loose.link["origin_slot"] = json!(source.1);
        loose.link["type"] = kind.clone();
    }
    // 截断独占前缀时原版会留下可继续拖动的线头。若父点仍被别的分支
    // 使用，则它已经有去向，不可重复挂一条悬空线。
    if let Some(parent) = prefix.last()
        && !routes
            .paths
            .iter()
            .chain(routes.floating.iter().map(|f| &f.path))
            .any(|p| p.contains(parent))
    {
        ensure!(old.0.is_some(), "旧上游是子图边界，无法保留悬空前缀");
        let link = json!({"id":crate::graph::next_id(g,false)?,"origin_id":old_src,
            "origin_slot":old.1,"target_id":-1,"target_slot":-1,"type":old_type});
        routes
            .floating
            .push(floating::Floating { link, path: prefix });
    }
    routes.write(g)?;
    verify_links(g)?;
    Ok(true)
}
