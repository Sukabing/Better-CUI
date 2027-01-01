//! LiteGraph 删除选中节点时会尝试绕过每个待删节点。只由画布删除命令调用，
//! 内部迁移、剪切和其它依赖纯删除的操作继续使用 graph::delete。
use super::*;
use crate::routes::{self, Piece};

/// 第一轮按端口下标一一匹配。第二轮按输入顺序寻找首个兼容输出，
/// 不再消费已重接的输出。1.58.5 默认启用第二轮，节点可单独关闭。
fn pairs(n: &V) -> Vec<(usize, usize)> {
    let outputs = list(&n["outputs"]);
    let mut exact = Vec::new();
    let mut fallback = Vec::new();
    for (i, input) in list(&n["inputs"]).iter().enumerate() {
        if input["link"].is_null() {
            continue;
        }
        let accepts = |p: &V| compatible(text(&input["type"]), text(&p["type"]));
        if outputs.get(i).is_some_and(accepts) {
            exact.push((i, i));
        }
        if n["flags"]["keepAllLinksOnBypass"] != false
            && let Some(j) = outputs.iter().position(accepts)
            && i != j
        {
            fallback.push((i, j));
        }
    }
    exact.extend(fallback);
    exact
}

/// 新连线只继承输入边的分线点。每次替换目标输入都会改变边表的下标，
/// 所以记录原边编号，在实际接线前重新找位置。虚拟边界不属于普通节点。
fn bridge(g: &mut V, idx: usize, input: usize, output: usize) -> Result<()> {
    let node = &g["nodes"][idx];
    let incoming = node["inputs"][input]["link"].clone();
    let targets = list(&node["outputs"][output]["links"]).to_vec();
    for id in targets {
        let links = list(&g["links"]);
        let Some(edge) = links.iter().position(|e| slot(e, 0) == &incoming) else {
            break;
        };
        let Some(out) = links.iter().find(|e| slot(e, 0) == &id) else {
            continue;
        };
        let nodes = list(&g["nodes"]);
        let Some(a) = nodes.iter().position(|n| &n["id"] == slot(&links[edge], 1)) else {
            continue;
        };
        let Some(b) = nodes.iter().position(|n| &n["id"] == slot(out, 3)) else {
            continue;
        };
        let src = port(&links[edge], 2)?;
        let dst = port(out, 4)?;
        // 通配或联合类型的中间口不能保证真实两端兼容。不可让断开的旧边
        // 覆盖另一条线，也不能把环路收缩成节点到自身的连接。
        if a == b
            || a == idx
            || b == idx
            || nodes[b]["inputs"][dst]["link"] != id
            || !compatible(
                text(&nodes[a]["outputs"][src]["type"]),
                text(&nodes[b]["inputs"][dst]["type"]),
            )
        {
            continue;
        }
        if routes::present(g) {
            routes::branch(g, Piece { edge, end: None }, false, (Some(b), dst))?;
        } else {
            connect(g, (a, src), (b, dst))?;
        }
    }
    Ok(())
}

/// 依照选区顺序逐点处理。上一节点新接好的边可能是下一个待删节点的输入，
/// 不能先把整个选区上的连线一起清空。调用方已验证选中下标并提供工作副本。
pub(super) fn reconnect_and_delete(g: &mut V, selection: &[usize]) -> Result<()> {
    if selection.is_empty() || selection.len() == list(&g["nodes"]).len() {
        delete(g, selection);
        return Ok(());
    }
    let ids: Vec<_> = selection
        .iter()
        .map(|&i| g["nodes"][i]["id"].clone())
        .collect();
    for id in ids {
        let Some(idx) = list(&g["nodes"]).iter().position(|n| n["id"] == id) else {
            continue;
        };
        for (input, output) in pairs(&g["nodes"][idx]) {
            bridge(g, idx, input, output)?;
        }
        delete(g, &[idx]);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
