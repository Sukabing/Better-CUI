//! 悬空连线只有一个固定端，另一个端点由最末分线点表示。
//! 两种工作流版本都把它保存在图顶层，端口反向引用和执行图只包含已接通的边。
use super::*;
use crate::relink::LinkStart;

/// 同时限制读入和图编辑生成的悬空路径总长度，共享部分按每条使用它的路径计数。
pub(super) const MAX_PATH_ITEMS: usize = 1_000_000;

#[derive(Clone)]
pub struct Floating {
    pub link: V,
    /// 按照 parentId 的根到末端排列。断开输出后可能有一组输入共用同一路径。
    pub path: Vec<u64>,
}
impl Floating {
    pub fn out(&self) -> bool {
        self.link["target_slot"] == -1
    }
    pub fn owner(&self) -> &V {
        slot(&self.link, if self.out() { 1 } else { 3 })
    }
    pub fn start(&self, g: &V) -> Result<LinkStart> {
        let out = self.out();
        let node = list(&g["nodes"])
            .iter()
            .position(|n| &n["id"] == self.owner())
            .context("找不到悬空连线节点")?;
        let end = (Some(node), port(&self.link, if out { 2 } else { 4 })?);
        ensure!(endpoint_port(g, end, out).is_object(), "找不到悬空连线端口");
        Ok(LinkStart::Floating(positive(&self.link["id"])?, end, out))
    }
    pub fn remap(&mut self, g: &mut V, idx: usize) -> Result<()> {
        self.link["id"] = crate::graph::next_id(g, false)?;
        let k = if self.out() { 1 } else { 3 };
        set_slot(&mut self.link, k, g["nodes"][idx]["id"].clone());
        Ok(())
    }
}

/// 所有 linkIds 都指向普通边。沿 parentId 逆向追溯悬空边，检查同一点不能
/// 同时指向两个不同的源。限制累计展开量，避免畸形文档反复展开超长公共路径。
pub(super) fn read(
    g: &V,
    points: &HashMap<u64, &V>,
    origins: &HashMap<u64, (&V, &V)>,
) -> Result<Vec<Floating>> {
    let mut result = vec![];
    if list(&g["floatingLinks"]).is_empty() {
        ensure!(
            points
                .values()
                .all(|p| p["floating"].is_null() && !list(&p["linkIds"]).is_empty()),
            "分线点没有连线"
        );
        return Ok(result);
    }
    let mut ids: HashSet<_> = list(&g["links"]).iter().map(|l| key(slot(l, 0))).collect();
    let mut fixed = HashMap::new();
    let mut tips = HashMap::new();
    let mut total = 0;
    for l in list(&g["floatingLinks"]) {
        ensure!(
            l.is_object() && ids.insert(key(&l["id"])),
            "悬空连线编号重复"
        );
        let f = Floating {
            link: l.clone(),
            path: vec![],
        };
        f.start(g)?;
        let out = f.out();
        let (i, j) = if out { (1, 3) } else { (3, 1) };
        ensure!(
            slot(l, j) == -1 && slot(l, j + 1) == -1 && slot(l, i) != -1,
            "悬空端标记错误"
        );
        let tip = positive(&l["parentId"])?;
        // LLink.disconnect 保留原有路径。一个输出仍只能有一个悬空末端，
        // 但从同一输出断开的多个下游输入可以指向同一枚末端圆点。
        ensure!(
            tips.insert(tip, out).is_none_or(|prior| !out && !prior),
            "悬空末端方向冲突或重复"
        );
        let source = (slot(l, i), slot(l, i + 1));
        let mut at = Some(tip);
        let mut path = vec![];
        while let Some(id) = at {
            total += 1;
            ensure!(
                path.len() < points.len() && total <= MAX_PATH_ITEMS,
                "悬空路径循环或过长"
            );
            let p = points.get(&id).context("悬空路径缺少分线点")?;
            if let Some(src) = origins.get(&id) {
                ensure!(out && *src == source, "悬空路径与普通连线来源冲突");
            }
            let owner = (out, source);
            let previous = *fixed.entry(id).or_insert(owner);
            ensure!(
                previous == owner || (!out && !previous.0),
                "悬空路径起点冲突"
            );
            path.push(id);
            at = parent(p)?;
        }
        path.reverse();
        result.push(Floating { path, ..f });
    }
    for (&id, p) in points {
        ensure!(
            fixed.contains_key(&id) || origins.contains_key(&id),
            "存在孤立分线点"
        );
        if let Some(&out) = tips.get(&id) {
            ensure!(
                p["floating"]["slotType"] == if out { "output" } else { "input" },
                "悬空端方向不符"
            );
        } else {
            ensure!(p["floating"].is_null(), "存在无主悬空端");
        }
    }
    Ok(result)
}

pub(super) fn index(
    lines: &[Floating],
    parents: &mut HashMap<u64, Option<u64>>,
) -> Result<HashMap<u64, bool>> {
    let mut tips = HashMap::new();
    for f in lines {
        let mut prev = None;
        for &id in &f.path {
            ensure!(*parents.entry(id).or_insert(prev) == prev, "分线点路径冲突");
            prev = Some(id);
        }
        ensure!(
            tips.insert(prev.context("悬空连线没有位置")?, f.out())
                .is_none_or(|prior| !f.out() && !prior),
            "悬空末端方向冲突或重复"
        );
    }
    Ok(tips)
}

/// 断开普通边时也要保留没有 linkIds 的悬空路径祖先，公共段只走一次。
pub(super) fn used(g: &V) -> HashSet<u64> {
    let mut used = HashSet::new();
    if !list(&g["floatingLinks"]).is_empty() {
        let points: HashMap<_, _> = list(&table(g)["reroutes"])
            .iter()
            .filter_map(|p| Some((p["id"].as_u64()?, p)))
            .collect();
        for l in list(&g["floatingLinks"]) {
            let mut at = l["parentId"].as_u64();
            while let Some(id) = at {
                if !used.insert(id) {
                    break;
                }
                at = points.get(&id).and_then(|p| p["parentId"].as_u64());
            }
        }
    }
    used
}

/// 删除固定端节点时同时移除该节点的悬空线，不碰其它分支和用户扩展字段。
pub fn detach_nodes(g: &mut V, ids: &[V]) {
    if list(&g["floatingLinks"]).is_empty() {
        return;
    }
    let old = used(g);
    if let Some(lines) = g["floatingLinks"].as_array_mut() {
        lines.retain(|l| !ids.contains(&l["origin_id"]) && !ids.contains(&l["target_id"]));
    }
    let keep = used(g);
    let base = if modern(g) { g } else { &mut g["extra"] };
    if let Some(points) = base.get_mut("reroutes").and_then(V::as_array_mut) {
        points.retain_mut(|p| {
            if p["id"]
                .as_u64()
                .is_some_and(|id| old.contains(&id) && !keep.contains(&id))
            {
                if let Some(m) = p.as_object_mut() {
                    m.shift_remove("floating");
                }
                !list(&p["linkIds"]).is_empty()
            } else {
                true
            }
        });
    }
}

/// 追加末端或从普通端口建立一条暂存路径。先在局部副本上完成全部校验。
pub fn park(doc: &V, sub: Option<usize>, start: LinkStart, at: Pos2) -> Result<(V, u64)> {
    let mut g = graph(doc, sub).clone();
    let mut routes = Routes::read(&g)?;
    let id = next_id(doc)?;
    routes.points.push(json!({"id":id,"pos":position(at)?}));
    if let LinkStart::Floating(old, ..) = start {
        routes
            .floating
            .iter_mut()
            .find(|f| f.link["id"] == old)
            .context("悬空线已不存在")?
            .path
            .push(id);
    } else {
        let end = start.fixed(&g)?[0];
        let out = !start.want_output();
        ensure!(end.0.is_some(), "虚拟子图端口不能挂起");
        ensure!(out || input_link(&g, end).is_null(), "此输入已有连线");
        let mut path = match start {
            LinkStart::Input(_) | LinkStart::Output(_) => vec![],
            LinkStart::Branch(seg, include) => {
                let len = routes.index(seg)? + usize::from(include && seg.end.is_some());
                routes.paths.get(seg.edge).context("分支不存在")?[..len].to_vec()
            }
            _ => anyhow::bail!("仅能保留新连线"),
        };
        path.push(id);
        let mut link = json!({"id":crate::graph::next_id(&mut g,false)?,"origin_id":-1,"origin_slot":-1,"target_id":-1,"target_slot":-1,"type":endpoint_port(&g,end,out)["type"]});
        let k = if out { 1 } else { 3 };
        set_slot(&mut link, k, endpoint_id(&g, end, out).clone());
        set_slot(&mut link, k + 1, json!(end.1));
        routes.floating.push(Floating { link, path });
    }
    routes.write(&mut g)?;
    Ok((g, id))
}

/// 从普通输出拖到悬空输入所在的圆点时，接回经过命中点的所有下游。
/// 命中祖先保留各分支；命中末端时只取该点及后缀，旧前缀可能仍被其它线头引用。
pub(super) fn connect_inputs(
    g: &mut V,
    mut routes: Routes,
    id: u64,
    source: Endpoint,
) -> Result<()> {
    let mut paths: HashMap<_, _> = list(&g["links"])
        .iter()
        .zip(routes.paths)
        .map(|(edge, path)| (key(slot(edge, 0)), path))
        .collect();
    let mut seen = HashSet::new();
    // 与用户在画布依次接线一样，先分配新边号、清理被替换的边，再重建点的引用。
    // 调用方始终在工作副本执行。遇到重复目标或不兼容的端口时整次回滚。
    for f in std::mem::take(&mut routes.floating) {
        if !f.out()
            && let Some(at) = f.path.iter().position(|&p| p == id)
        {
            let target = f.start(g)?.fixed(g)?[0];
            ensure!(seen.insert(target), "悬空分支重复指向同一输入");
            wire(g, source, target)?;
            paths.insert(key(input_link(g, target)), f.path[at..].to_vec());
        } else {
            routes.floating.push(f);
        }
    }
    ensure!(!seen.is_empty(), "悬空输入已变化");
    routes.paths = list(&g["links"])
        .iter()
        .map(|edge| {
            paths
                .remove(&key(slot(edge, 0)))
                .context("重接后连线路径缺失")
        })
        .collect::<Result<_>>()?;
    routes.write(g)?;
    verify_links(g)
}

/// 接通时把路径交给新建的执行边。被替换输入原有的边可能和它共用父点，
/// 必须按边号重建路径，不能沿用删除前的数组下标。
pub fn finish(g: &mut V, id: u64, end: Endpoint, other: Option<u64>) -> Result<()> {
    let mut routes = Routes::read(g)?;
    let idx = routes
        .floating
        .iter()
        .position(|f| f.link["id"] == id)
        .context("悬空线已不存在")?;
    if other.is_none() && !routes.floating[idx].out() {
        let tip = *routes.floating[idx].path.last().context("找不到悬空端")?;
        if routes
            .floating
            .iter()
            .enumerate()
            .any(|(i, f)| i != idx && f.path.first() == routes.floating[idx].path.first())
        {
            // 同一悬空树上拖动一个手柄时不能反转公共路径，否则其它分支会丢失父点。
            return connect_inputs(g, routes, tip, end);
        }
    }
    let f = routes.floating.remove(idx);
    let fixed = f.start(g)?.fixed(g)?[0];
    let out = f.out();
    let mut path = f.path;
    if !out {
        path.reverse();
    }
    if let Some(other) = other {
        let i = routes
            .floating
            .iter()
            .position(|f| f.link["id"] == other)
            .context("第二个悬空线头已不存在")?;
        let mut peer = routes.floating.remove(i);
        ensure!(
            peer.out() != out && peer.start(g)?.fixed(g)?[0] == end,
            "两个悬空线头方向不符"
        );
        // 两端的 parentId 链都朝向各自固定节点。接通后统一从输出走到输入。
        if out {
            path.extend(peer.path.into_iter().rev());
        } else {
            peer.path.extend(path);
            path = peer.path;
        }
    }
    let mut old: HashMap<_, _> = list(&g["links"])
        .iter()
        .zip(routes.paths)
        .map(|(l, p)| (key(slot(l, 0)), p))
        .collect();
    let (a, b) = if out { (fixed, end) } else { (end, fixed) };
    wire(g, a, b)?;
    routes.paths = list(&g["links"])
        .iter()
        .map(|l| old.remove(&key(slot(l, 0))).unwrap_or_else(|| path.clone()))
        .collect();
    routes.write(g)?;
    verify_links(g)
}

/// 重新排序子图实例或动态节点的端口时，悬空连线也要参与槽位映射。
/// 不允许把尚未接通的线悄悄挪给同一行的新参数。
pub fn remap_slots(
    g: &mut V,
    node: &V,
    out: bool,
    map: impl Fn(usize) -> Option<usize>,
) -> Result<()> {
    let k = if out { 1 } else { 3 };
    for l in g
        .get_mut("floatingLinks")
        .and_then(V::as_array_mut)
        .into_iter()
        .flatten()
    {
        if slot(l, k) == node {
            let i = port(l, k + 1)?;
            let j = map(i).context("请先删除待移除端口的悬空线")?;
            if i != j {
                set_slot(l, k + 1, json!(j));
            }
        }
    }
    Ok(())
}
