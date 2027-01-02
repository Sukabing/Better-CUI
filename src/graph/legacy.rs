//! 旧版 Reroute 是有输入和输出的虚拟节点。沿整条链推导类型，和图上的
//! 几何分线点分开处理。读取/绘制只构建 Chain，只有手动改线才清理不兼容支路。
use super::*;
use std::collections::HashMap;

pub const CLASS: &str = "Reroute";

pub fn create(pos: [f32; 2]) -> V {
    json!({"type":CLASS,"pos":pos,"size":[75,26],"flags":{},"mode":0,
        "inputs":[{"name":"","type":"*","link":null}],
        "outputs":[{"name":"","type":"*","links":null}],
        "properties":{"showOutputText":false,"horizontal":false}})
}

pub(crate) fn standard(n: &V) -> bool {
    n["type"] == CLASS
        && list(&n["inputs"]).len() == 1
        && list(&n["outputs"]).len() == 1
        && n["inputs"][0].is_object()
        && n["outputs"][0].is_object()
}

/// 仅沿旧分线节点回溯，普通执行节点可能有自己的循环语义。接线前拒绝
/// 闭环，原工作流里意外存在的环也不能使鼠标拖动或布局构造陷入死循环。
pub fn check_cycle(g: &V, from: Endpoint, to: Endpoint) -> Result<()> {
    let ((Some(mut i), _), (Some(dst), _)) = (from, to) else {
        return Ok(());
    };
    let nodes = list(&g["nodes"]);
    if !standard(&g["nodes"][dst]) || !standard(&g["nodes"][i]) {
        return Ok(());
    }
    let ids: HashMap<_, _> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (&n["id"], i))
        .collect();
    let links: HashMap<_, _> = list(&g["links"])
        .iter()
        .map(|l| (slot(l, 0), slot(l, 1)))
        .collect();
    let mut seen = HashSet::new();
    while standard(&nodes[i]) {
        ensure!(i != dst && seen.insert(i), "旧版分线节点不能相互循环");
        let Some(&prev) = links
            .get(&nodes[i]["inputs"][0]["link"])
            .and_then(|src| ids.get(*src))
        else {
            break;
        };
        i = prev;
    }
    Ok(())
}

/// 输出端口只认实际来源。断开来源后仍可从下游得到显示用的名称和线色，
/// 但不能因此锁死输出端的通配类型。索引仅在本次图快照中有效。
#[derive(Default)]
pub struct Chain {
    pub members: Vec<usize>,
    pub edges: Vec<usize>,
    pub label: String,
    actual: String,
    widget: bool,
    incompatible: Vec<V>,
}

pub fn chains(g: &V) -> Vec<Chain> {
    let nodes = list(&g["nodes"]);
    if !nodes.iter().any(standard) {
        return vec![];
    }
    let ids: HashMap<_, _> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (&n["id"], i))
        .collect();
    let links: HashMap<_, _> = list(&g["links"])
        .iter()
        .enumerate()
        .map(|(i, l)| (slot(l, 0), (i, l)))
        .collect();
    let mut seen = HashSet::new();
    let mut result = vec![];
    for (i, n) in nodes.iter().enumerate().filter(|(_, n)| standard(n)) {
        let mut chain = Chain::default();
        let input = &n["inputs"][0]["link"];
        if !input.is_null() {
            let Some(&(idx, l)) = links.get(input) else {
                continue;
            };
            let parent = ids.get(slot(l, 1)).copied();
            if parent.is_some_and(|j| standard(&nodes[j])) {
                continue;
            }
            if parent.is_none() && slot(l, 1) != &g["inputNode"]["id"] {
                continue;
            }
            let Ok(o) = port(l, 2) else { continue };
            chain.actual = text(&endpoint_port(g, (parent, o), true)["type"]).to_owned();
            chain.edges.push(idx);
        }
        // 先处理当前节点的所有普通下游，再按栈访问分支。没有根的循环不会进入此处。
        let mut stack = vec![i];
        while let Some(j) = stack.pop() {
            if !seen.insert(j) {
                continue;
            }
            chain.members.push(j);
            for id in output_links(g, (Some(j), 0)) {
                let Some(&(edge, l)) = links.get(id) else {
                    continue;
                };
                chain.edges.push(edge);
                let target = ids.get(slot(l, 3)).copied();
                if let Some(k) = target
                    && standard(&nodes[k])
                {
                    stack.push(k);
                    continue;
                }
                if target.is_none() && slot(l, 3) != &g["outputNode"]["id"] {
                    continue;
                }
                let Ok(k) = port(l, 4) else { continue };
                let p = endpoint_port(g, (target, k), false);
                let kind = text(&p["type"]);
                if !compatible(&chain.actual, kind) {
                    // 子图边界属于共享定义，普通节点改线不应顺手删除它的接口。
                    if target.is_some() {
                        chain.incompatible.push(id.clone());
                    }
                } else {
                    chain.widget |= p["widget"].is_object();
                    if !kind.is_empty() {
                        chain.label = kind.to_owned();
                    }
                }
            }
        }
        if !chain.actual.is_empty() {
            chain.label.clone_from(&chain.actual)
        } else {
            chain.actual = "*".into()
        }
        if chain.label.is_empty() {
            chain.label = "*".into()
        }
        result.push(chain);
    }
    result
}

fn display(n: &mut V, label: &str) {
    let name = if n["properties"]["showOutputText"] == true {
        label
    } else {
        ""
    };
    n["outputs"][0]["name"] = json!(name);
    // 浏览器按 UTF-16 单元计算宽度，保存时保留 90.4 等小数而不引入 f32 尾数。
    let width = (400 + 84 * name.encode_utf16().count()).max(750);
    let w = if width.is_multiple_of(10) {
        json!(width / 10)
    } else {
        json!(width as f64 / 10.)
    };
    if n["size"].is_object() {
        n["size"]["0"] = w;
        n["size"]["1"] = json!(26);
    } else {
        n["size"] = json!([w, 26])
    }
}

pub fn toggle(g: &V, i: usize) -> Result<V> {
    let mut node = g["nodes"][i].clone();
    ensure!(
        standard(&node) && (node["properties"].is_object() || node["properties"].is_null()),
        "分线节点缺少端口或属性无效"
    );
    let kind = chains(g)
        .into_iter()
        .find(|c| c.members.contains(&i))
        .map(|c| c.label)
        .unwrap_or_else(|| text(&node["outputs"][0]["type"]).to_owned());
    node["properties"]["showOutputText"] = json!(node["properties"]["showOutputText"] != true);
    display(&mut node, &kind);
    Ok(node)
}

/// 比较本次手势前后的边，两端都参与检测。移线会复用 ID，不能只比较数量。
/// 仅调整被触及的链，避免移动其他节点或打开旧文件时改写用户的自定义数据。
pub fn after_links(g: &mut V, prior: &V) {
    if !list(&g["nodes"]).iter().any(standard) {
        return;
    }
    if verify_links(g).is_err() {
        // 第三方工作流有时只在无关节点的 outputs[].links 中遗留旧编号。
        // 用修复副本证明边和输入完整、所有分线节点自身的反向引用正确。
        // 绝不把副本写回。真正有歧义的图保留现状，不自动删除任何支路。
        let Ok((checked, _)) = repair_outputs(g) else {
            return;
        };
        if list(&g["nodes"])
            .iter()
            .zip(list(&checked["nodes"]))
            .any(|(n, fixed)| standard(n) && n != fixed)
        {
            return;
        }
    }
    let mut changed = HashSet::new();
    let mut remove = vec![];
    {
        let mut old: HashMap<_, _> = list(&prior["links"])
            .iter()
            .map(|l| (slot(l, 0), l))
            .collect();
        let links: HashMap<_, _> = list(&g["links"]).iter().map(|l| (slot(l, 0), l)).collect();
        let mut new = HashSet::new();
        for l in list(&g["links"]) {
            if let Some(before) = old.remove(slot(l, 0)) {
                if (1..=5).all(|k| slot(l, k) == slot(before, k)) {
                    continue;
                }
                changed.extend([slot(before, 1).clone(), slot(before, 3).clone()]);
            }
            changed.extend([slot(l, 1).clone(), slot(l, 3).clone()]);
            new.insert(slot(l, 0));
        }
        for l in old.values() {
            changed.extend([slot(l, 1).clone(), slot(l, 3).clone()]);
        }
        if changed.is_empty() {
            return;
        }
        // 未接来源时，先连 IMAGE 再连 MASK 等互斥目标，原版只保留最后建立的支路。
        // 既存混合端口在未新增输出时必须保持原状。
        for n in list(&g["nodes"])
            .iter()
            .filter(|n| standard(n) && n["outputs"][0]["type"] == "*")
        {
            let Some((last, others)) = list(&n["outputs"][0]["links"]).split_last() else {
                continue;
            };
            if others.is_empty() || !new.contains(last) {
                continue;
            }
            let kinds: HashSet<_> = others
                .iter()
                .chain([last])
                .filter_map(|id| links.get(id))
                .map(|l| text(slot(l, 5)))
                .filter(|t| !matches!(*t, "" | "*"))
                .collect();
            if kinds.len() > 1 {
                remove.extend_from_slice(others);
            }
        }
        for id in &remove {
            if let Some(l) = links.get(id) {
                changed.insert(slot(l, 3).clone());
            }
        }
    }
    for id in remove {
        disconnect(g, &id)
    }
    for chain in chains(g) {
        if !chain
            .members
            .iter()
            .any(|&i| changed.contains(&g["nodes"][i]["id"]))
        {
            continue;
        }
        for i in chain.members {
            let node = &mut g["nodes"][i];
            node["outputs"][0]["type"] = json!(chain.actual);
            display(node, &chain.label);
            let p = &mut node["inputs"][0];
            if chain.widget && p["widget"].is_null() {
                p["widget"] = json!({"name":"value"});
            } else if !chain.widget && p["widget"] == json!({"name":"value"}) {
                p.as_object_mut().unwrap().remove("widget");
            }
        }
        for id in chain.incompatible {
            disconnect(g, &id)
        }
    }
}
