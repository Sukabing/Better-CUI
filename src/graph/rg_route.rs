//! rgthree 的分线节点由浏览器注册。只在后端没有同名实体时透传，
//! 不把文件格式、方向和扩展属性改写为内置的旧版 Reroute。
use super::*;

pub const CLASS: &str = "Reroute (rgthree)";

pub fn is_virtual(class: &str, catalog: &V) -> bool {
    class == CLASS && catalog.get(CLASS).is_none()
}

fn one_port(ports: &V) -> bool {
    matches!(list(ports), [p] if p.is_object())
}

pub fn compact(n: &V, catalog: &V) -> bool {
    is_virtual(text(&n["type"]), catalog) && one_port(&n["inputs"]) && one_port(&n["outputs"])
}

/// 虚拟节点会从执行图中消失。对格式异常的节点不能猜测要使用哪个端口，
/// 也不能因为输入的 link 误指向另一条边就接管其他分支的来源。
pub fn upstream<'a>(g: &V, n: &'a V, port: usize) -> Result<&'a V> {
    ensure!(
        port == 0 && one_port(&n["inputs"]) && one_port(&n["outputs"]),
        "rgthree 分线节点 #{} 需要单输入和单输出",
        key(&n["id"])
    );
    let link = &n["inputs"][0]["link"];
    if !link.is_null() {
        let mut edges = list(&g["links"])
            .iter()
            .filter(|l| slot(l, 0) == link || slot(l, 3) == &n["id"]);
        ensure!(
            edges
                .next()
                .is_some_and(|l| slot(l, 0) == link && slot(l, 3) == &n["id"] && slot(l, 4) == 0)
                && edges.next().is_none(),
            "rgthree 分线节点 #{} 的输入连线缺失或冲突",
            key(&n["id"])
        );
    }
    Ok(link)
}

/// 原版会从 properties.size 恢复尺寸，拖动边角后需要同步写回。
pub fn size(n: &V) -> [f32; 2] {
    for raw in [&n["properties"]["size"], &n["size"]] {
        let dims = pair(raw);
        if dims.iter().all(|&v| (10.0..1e8).contains(&v)) {
            return dims;
        }
    }
    [40., 30.]
}
