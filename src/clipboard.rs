//! 普通粘贴只复制选区内部连线。Ctrl+Shift+V 另行解析当前图中的上游，
//! 只接入新建节点。失败时不更改目标图。
use crate::graph::*;
use anyhow::{Context, Result, ensure};
use serde_json::{Value as V, json};
use std::collections::{HashMap, HashSet};
mod definitions;
mod exchange;
mod incoming;
mod named;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PasteMode {
    Plain,
    WithInputs,
    Duplicate,
}
#[cfg(windows)]
pub use exchange::paste_event;
/// 重名来源无法安全粘回。剪切前先检查，避免覆盖剪贴板后再删除原节点。
pub(crate) fn publish(ctx: &egui::Context, fragment: &V, catalog: &V, cut: bool) -> Result<()> {
    if cut {
        named::groups(fragment, catalog)?;
    }
    exchange::publish(ctx, fragment)
}

/// 仅供固定示例窗口回放，不读取或写入系统剪贴板。
pub(crate) fn replay_data() -> Result<String> {
    let doc = parse(include_str!("../examples/routed-subgraph.json"))?;
    let ids = (0..list(&doc["nodes"]).len()).collect::<Vec<_>>();
    let html = exchange::html(&selection(&doc, None, &ids)?)?;
    exchange::extract(&html).context("示例剪贴板编码失败")
}
/// 隐藏窗口使用合成框走浏览器元数据路径，禁止在诊断中读取真实剪贴板。
pub(crate) fn replay_group_data(mixed: bool) -> Result<String> {
    let fragment = group_fragment(&[
        json!({"id":7,"title":"分组测试","bounding":[200,200,360,240],"flags":{}}),
    ])?;
    let mut data = fragment;
    if mixed {
        data["nodes"] = json!([{"id":9,"type":"StringConcatenate","pos":[250,270],"size":[180,120],"inputs":[],"outputs":[],"flags":{}}]);
    }
    exchange::extract(&exchange::html(&data)?).context("示例分组编码失败")
}
/// 与紧随的 Paste 配对。普通粘贴、菜单粘贴及 Ctrl+D 不会合成该按键。
pub(crate) fn connected_key() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::V,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
    }
}

const LIMIT: usize = 16 * 1024 * 1024;

pub fn copy(g: &V, ids: &[usize]) -> Result<V> {
    let nodes: Vec<_> = ids.iter().map(|&i| &g["nodes"][i]).collect();
    let selected: HashSet<_> = nodes.iter().map(|n| key(&n["id"])).collect();
    let includes = |v: &V| selected.contains(&key(v));
    let links: Vec<_> = list(&g["links"])
        .iter()
        .filter(|l| includes(slot(l, 1)) && includes(slot(l, 3)))
        .collect();
    let mut fragment = json!({"format":"Better-CUI/1","nodes":nodes,"links":links});
    // 旧格式的链接外观不在边数组里。只保留选区内边的扩展，交给路径写入器
    // 重算 parentId，而不是把原图的全部点和其他分支标签一起带走。
    if !list(&g["extra"]["linkExtensions"]).is_empty() {
        let internal: HashSet<_> = links.iter().map(|l| key(slot(l, 0))).collect();
        let ext: Vec<_> = list(&g["extra"]["linkExtensions"])
            .iter()
            .filter(|e| internal.contains(&key(&e["id"])))
            .cloned()
            .collect();
        fragment["extra"] = json!({"linkExtensions":ext});
    }
    if let Some(table) = g["extra"]["linkPresentation"].as_object() {
        // 只复制选区内部的边，外部同编号边不能影响目标图。
        for link in &links {
            let id = key(slot(link, 0));
            if let Some(data) = table.get(&id) {
                fragment["extra"]["linkPresentation"][&id] = data.clone();
            }
        }
    }
    crate::routes::subset(g, &mut fragment)?;
    Ok(fragment)
}
#[cfg(test)]
pub fn paste(
    doc: &V,
    sub: Option<usize>,
    data: &str,
    at: Option<[f32; 2]>,
) -> Result<(V, Vec<usize>)> {
    ensure!(data.len() < LIMIT, "剪贴板片段过大");
    let mut fragment = parse(data)?;
    ensure!(
        fragment["format"] == "Better-CUI/1",
        "不是 Better-CUI 节点片段"
    );
    named::prepare(graph(doc, sub), &mut fragment, &V::Null, PasteMode::Plain)?;
    paste_nodes(doc, sub, &fragment, at, Default::default())
}

/// 不可复制的框也不能剪切。先验证再发布，避免删除后才发现无法粘回。
fn validate_group(group: &V) -> Result<()> {
    let bounds = list(&group["bounding"]);
    ensure!(
        bounds.len() >= 4
            && bounds[..4]
                .iter()
                .all(|v| v.is_number() && num(v).abs() < 1e8)
            && num(&bounds[2]) > 0.
            && num(&bounds[3]) > 0.,
        "无效分组坐标"
    );
    Ok(())
}

/// 全文档共享编号空间。只修改目标图，保留未知属性及坐标数组尾部扩展。
fn append_groups(doc: &V, out: &mut V, groups: &[V], delta: [f32; 2]) -> Result<()> {
    if groups.is_empty() {
        return Ok(());
    }
    let mut group_id = std::iter::once(doc)
        .chain(subgraphs(doc))
        .flat_map(|g| {
            list(&g["groups"])
                .iter()
                .filter_map(|g| g["id"].as_u64())
                .chain(g["state"]["lastGroupId"].as_u64())
        })
        .max()
        .unwrap_or_default();
    for group in groups {
        let mut added = group.clone();
        validate_group(group)?;
        group_id = group_id.checked_add(1).context("分组编号耗尽")?;
        added["id"] = json!(group_id);
        for i in 0..2 {
            // LiteGraph 的节点粘贴直接 setPos，分组则调用 move，固定组不跟随指针。
            let v = num(&group["bounding"][i])
                + if group["flags"]["pinned"] == true {
                    0.
                } else {
                    delta[i]
                };
            ensure!(v.abs() < 1e8, "分组位置超出范围");
            // 固定框以及零偏移时保留原始 JSON 数字精度。
            if group["flags"]["pinned"] != true && delta[i] != 0. {
                added["bounding"][i] = json!(v);
            }
        }
        if out["groups"].is_null() {
            out["groups"] = json!([]);
        }
        out["groups"]
            .as_array_mut()
            .context("无效分组列表")?
            .push(added);
        if out["state"].is_object() {
            out["state"]["lastGroupId"] = json!(group_id);
        }
    }
    Ok(())
}

/// 标题选区和移动时的成员表是两回事。只复制显式选中的框，不遍历内部节点或嵌套组。
pub(crate) fn group_fragment(groups: &[V]) -> Result<V> {
    ensure!(!groups.is_empty(), "未选择分组");
    for group in groups {
        validate_group(group)?;
    }
    let fragment = json!({"format":"Better-CUI/1","nodes":[],"groups":groups,
                          "links":[],"reroutes":[],"subgraphs":[]});
    ensure!(fragment.to_string().len() < LIMIT, "剪贴板片段过大");
    Ok(fragment)
}

/// 独立框没有节点、路径或子图依赖。禁止借空节点片段安装定义或静默丢弃断线，
/// 也不应为一次粘贴修改其他图的编号、端口或路径表。
fn paste_groups(
    doc: &V,
    sub: Option<usize>,
    fragment: &V,
    at: Option<[f32; 2]>,
) -> Result<(V, Vec<usize>, usize)> {
    let groups = list(&fragment["groups"]);
    ensure!(
        !groups.is_empty()
            && fragment.get("version").is_none()
            && ["links", "reroutes", "subgraphs"]
                .iter()
                .all(|k| fragment[*k].as_array().is_some_and(Vec::is_empty))
            && ["inputLinks", "inputReroutes", "floatingLinks"]
                .iter()
                .all(|k| fragment[*k].is_null()
                    || fragment[*k].as_array().is_some_and(Vec::is_empty))
            && fragment["definitions"].is_null()
            && fragment["extra"].is_null(),
        "需要只包含分组的选区"
    );
    let mut min = [f32::INFINITY; 2];
    for group in groups {
        validate_group(group)?;
        let xy = pair(&group["bounding"]);
        min[0] = min[0].min(xy[0]);
        min[1] = min[1].min(xy[1]);
    }
    let delta = at.map_or([32.; 2], |p| [p[0] - min[0], p[1] - min[1]]);
    let mut result = doc.clone();
    append_groups(doc, graph_mut(&mut result, sub), groups, delta)?;
    Ok((result, vec![], 0))
}

fn paste_nodes(
    doc: &V,
    sub: Option<usize>,
    fragment: &V,
    at: Option<[f32; 2]>,
    inputs: incoming::Plan,
) -> Result<(V, Vec<usize>)> {
    let g = graph(doc, sub);
    let mut out = g.clone();
    let mut map = HashMap::new();
    let mut selection = vec![];
    let nodes = list(&fragment["nodes"]);
    ensure!(!nodes.is_empty(), "未选择节点");
    let mut min = [f32::INFINITY; 2];
    for n in nodes {
        let xy = pair(&n["pos"]);
        for i in 0..2 {
            min[i] = min[i].min(xy[i]);
        }
    }
    // LiteGraph 以包括分组与分线点在内的整个选区左上角作为指针锚点。
    let routes = crate::routes::Routes::read(fragment)?;
    for xy in list(&fragment["groups"])
        .iter()
        .map(|g| pair(&g["bounding"]))
        .chain(
            routes
                .points
                .iter()
                .chain(&inputs.points)
                .map(|p| pair(&p["pos"])),
        )
    {
        min[0] = min[0].min(xy[0]);
        min[1] = min[1].min(xy[1]);
    }
    let delta = at.map_or([32.; 2], |p| [p[0] - min[0], p[1] - min[1]]);
    append_groups(doc, &mut out, list(&fragment["groups"]), delta)?;
    for node in nodes {
        let mut n = node.clone();
        for p in n["inputs"].as_array_mut().into_iter().flatten() {
            p["link"] = V::Null;
        }
        for p in n["outputs"].as_array_mut().into_iter().flatten() {
            p["links"] = json!([]);
        }
        let mut xy = pair(&n["pos"]);
        for i in 0..2 {
            xy[i] += delta[i];
            ensure!(xy[i].abs() < 1e8, "粘贴位置超出范围");
        }
        set_pair(&mut n["pos"], xy);
        let idx = insert(&mut out, n)?;
        map.insert(key(&node["id"]), idx);
        selection.push(idx);
    }
    let mut occupied = HashSet::new();
    let mut links = HashSet::new();
    for link in list(&fragment["links"]) {
        ensure!(
            links.insert(key(slot(link, 0)))
                && occupied.insert((key(slot(link, 3)), key(slot(link, 4)))),
            "片段重复连线"
        );
        let endpoint = |i| -> Result<_> {
            let idx = *map.get(&key(slot(link, i))).context("片段中缺少节点")?;
            let slot = slot(link, i + 1).as_u64().context("片段中端口无效")?;
            Ok((idx, slot as usize))
        };
        connect(&mut out, endpoint(1)?, endpoint(3)?)?;
        exchange::presentation(&mut out, fragment, link)?;
    }
    crate::routes::append(
        doc,
        &mut out,
        fragment,
        list(&g["links"]).len(),
        delta.into(),
    )?;
    inputs.apply(doc, g, &mut out, &map, delta)?;
    Ok((out, selection))
}

/// UI 剪贴板携带可达的子图定义。低层 copy 仍可用于同图内部需要共享定义的操作。
pub fn selection(doc: &V, sub: Option<usize>, ids: &[usize]) -> Result<V> {
    selection_with_points(doc, sub, ids, &HashSet::new())
}

pub fn selection_with_points(
    doc: &V,
    sub: Option<usize>,
    ids: &[usize],
    points: &HashSet<u64>,
) -> Result<V> {
    let g = graph(doc, sub);
    ensure!(
        !ids.is_empty() && ids.iter().all(|&i| i < list(&g["nodes"]).len()),
        "选择无效"
    );
    let mut fragment = copy(g, ids)?;
    incoming::capture(g, &mut fragment, points)?;
    fragment["subgraphs"] = definitions::reachable(&fragment, subgraphs(doc))?;
    ensure!(fragment.to_string().len() < LIMIT, "剪贴板片段过大");
    Ok(fragment)
}

/// 复制以画布显式选区为准。即使单击了图中唯一的节点，也不能猜测用户全选了框。
/// 校验框后再发布剪贴板，避免剪切后只能粘回节点，丢失无效框。
pub(crate) fn selection_items(
    doc: &V,
    sub: Option<usize>,
    ids: &[usize],
    points: &HashSet<u64>,
    groups: &std::collections::BTreeSet<usize>,
) -> Result<V> {
    let g = graph(doc, sub);
    let frames = groups
        .iter()
        .map(|&i| list(&g["groups"]).get(i).cloned().context("分组选区已失效"))
        .collect::<Result<Vec<_>>>()?;
    if ids.is_empty() {
        ensure!(
            points.is_empty(),
            "不能单独复制分线点，请同时选择它连接的节点"
        );
        return group_fragment(&frames);
    }
    let mut fragment = selection_with_points(doc, sub, ids, points)?;
    if !frames.is_empty() {
        for frame in &frames {
            validate_group(frame)?;
        }
        fragment["groups"] = V::Array(frames);
        ensure!(fragment.to_string().len() < LIMIT, "剪贴板片段过大");
    }
    Ok(fragment)
}

/// 高层粘贴以完整文档为事务。任何一条边或子图定义校验失败都不会写入原文档。
#[cfg(test)]
pub fn paste_document(
    doc: &V,
    sub: Option<usize>,
    data: &str,
    at: Option<[f32; 2]>,
) -> Result<(V, Vec<usize>)> {
    paste_with_catalog(doc, sub, data, at, &V::Null, PasteMode::Plain)
        .map(|(doc, ids, _)| (doc, ids))
}

/// API 剪贴板走既有片段粘贴路径，重新分配所有节点与边号。解析失败
/// 不创建撤销点，也不把外部编号当作目标画布已有节点。
pub fn paste_with_catalog(
    doc: &V,
    sub: Option<usize>,
    data: &str,
    at: Option<[f32; 2]>,
    catalog: &V,
    mode: PasteMode,
) -> Result<(V, Vec<usize>, usize)> {
    ensure!(data.len() < LIMIT, "剪贴板片段过大");
    let data: V = serde_json::from_str(data.trim_start_matches('\u{feff}'))?;
    let fragment = if crate::api_import::is_api(&data) {
        let mut graph = crate::api_import::restore(&data, catalog)?;
        graph["format"] = json!("Better-CUI/1");
        graph
    } else {
        validate(data)?
    };
    paste_fragment(doc, sub, fragment, at, catalog, mode)
}

/// Alt 按下只复制命中的单个节点，连到它的线、悬空线和所在组均留在原图。
/// 即使图中只有一个节点也不能触发全选复制组的行为。直接传内存片段，
/// 不访问系统剪贴板。子图的定义仍通过标准粘贴路径分离并重新编号。
pub fn clone_node(
    doc: &V,
    sub: Option<usize>,
    index: usize,
    catalog: &V,
    travel: egui::Vec2,
) -> Result<(V, usize)> {
    let node = list(&graph(doc, sub)["nodes"])
        .get(index)
        .context("复制目标不存在")?;
    let [x, y] = pair(&node["pos"]);
    let travel = if crate::canvas::pinned(node) {
        egui::Vec2::ZERO
    } else {
        travel
    };
    let mut fragment = json!({"format":"Better-CUI/1","nodes":[node],"links":[]});
    fragment["subgraphs"] = definitions::reachable(&fragment, subgraphs(doc))?;
    let at = [x + 5. + travel.x, y + 5. + travel.y];
    let (updated, ids, _) =
        paste_fragment(doc, sub, fragment, Some(at), catalog, PasteMode::Duplicate)?;
    let [id] = ids.as_slice() else {
        anyhow::bail!("复制节点数量异常")
    };
    Ok((updated, *id))
}

/// 蓝图的根实例没有外部连线。与片段粘贴共用定义分离、编号重排和代理修复，
/// 但不读写系统剪贴板，也不允许从目标文档猜测应该连接的上游。
pub(crate) fn place_blueprint(
    doc: &V,
    sub: Option<usize>,
    fragment: &V,
    pos: [f32; 2],
    catalog: &V,
) -> Result<(V, usize)> {
    let (updated, ids, _) = paste_fragment(
        doc,
        sub,
        fragment.clone(),
        Some(pos),
        catalog,
        PasteMode::Plain,
    )?;
    let [index] = ids.as_slice() else {
        anyhow::bail!("蓝图必须恰好包含一个子图实例")
    };
    Ok((updated, *index))
}

fn paste_fragment(
    doc: &V,
    sub: Option<usize>,
    mut fragment: V,
    at: Option<[f32; 2]>,
    catalog: &V,
    mode: PasteMode,
) -> Result<(V, Vec<usize>, usize)> {
    if list(&fragment["nodes"]).is_empty() {
        return paste_groups(doc, sub, &fragment, at);
    }
    // normalize 会移除跨选区的边，先保存能够重连的上游。
    let inputs = if mode == PasteMode::WithInputs {
        incoming::Plan::read(graph(doc, sub), &fragment)?
    } else {
        Default::default()
    };
    let skipped = inputs.skipped;
    if fragment["format"] != "Better-CUI/1" {
        exchange::normalize(&mut fragment)?;
    }
    let mut result = doc.clone();
    let defs = definitions::detach(&mut fragment)?;
    named::prepare(graph(doc, sub), &mut fragment, catalog, mode)?;
    if !defs.is_empty() || !subgraphs(doc).is_empty() {
        definitions::reserve(&mut result, sub);
    }
    let (g, selected) = paste_nodes(&result, sub, &fragment, at, inputs)?;
    *graph_mut(&mut result, sub) = g;
    definitions::install(&mut result, defs)?;
    // 复制时代理来源编号已完成重映射，安装定义后才可以解析对应字段。
    if !crate::subgraph::proxy::pending(doc) && crate::subgraph::proxy::pending(&result) {
        result = crate::subgraph::proxy::prepare(result, catalog, "").0;
    }
    Ok((result, selected, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clone_only_internal_wires() {
        let doc = parse(crate::SAMPLE).unwrap();
        let s = copy(&doc, &[0, 4]).unwrap().to_string();
        let (g, selected) = paste(&doc, None, &s, None).unwrap();
        assert_eq!(selected, [6, 7]);
        assert_eq!(list(&g["links"]).len(), 6);
        assert_eq!(g["nodes"][6]["outputs"][0]["links"], json!([6]));
        assert_eq!(g["nodes"][7]["inputs"][0]["link"], 6);
        assert!(g["nodes"][7]["inputs"][1]["link"].is_null());
        assert_eq!(g["nodes"][7]["outputs"][0]["links"], json!([]));
    }
}

#[cfg(test)]
mod exchange_tests;
