//! ComfyUI V3 动态组合框会根据当前选项插入子控件。后端以点分名称
//! 接收参数，画布文件却可能只存位置数组；两条路径必须用相同的遍历顺序。
use crate::{
    graph::{list, text},
    prompt,
};
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value as V, json};
pub const TYPE: &str = "COMFY_DYNAMICCOMBO_V3";
pub(crate) mod talk;
mod ultratex;
pub fn enabled(meta: &V) -> bool {
    prompt::fields(meta).any(|(_, s)| s[0] == TYPE)
}
pub fn choice<'a>(s: &V, entry: &'a V) -> &'a V {
    if s[0] == TYPE { &entry["key"] } else { entry }
}
pub(crate) fn initial(s: &V) -> V {
    s[1].get("default")
        .cloned()
        .or_else(|| prompt::options(s).first().map(|v| choice(s, v).clone()))
        .unwrap_or_else(|| match text(&s[0]) {
            "INT" | "FLOAT" => json!(0),
            "BOOLEAN" => json!(false),
            _ => json!(""),
        })
}

struct Field<'a> {
    name: String,
    spec: &'a V,
    value: V,
}
/// TextGenerate 等 V3 分支只给出 inputs，排序过的目录丢失了子控件原顺序。
/// 已有画布的 widget 端口仍保留点分全名和相对顺序。只有当前层的控件能
/// 一一对应时才使用它们，不能拿旧分支的半套端口推断新分支的位置。
fn saved_branch_order(node: &V, schema: &V, prefix: &str) -> Option<V> {
    let mut saved = Vec::new();
    for port in list(&node["inputs"]) {
        let Some(name) = port["widget"]["name"]
            .as_str()
            .and_then(|name| name.strip_prefix(prefix))
            .filter(|name| !name.contains('.'))
        else {
            continue;
        };
        if port["name"] != port["widget"]["name"] || saved.contains(&name) {
            return None;
        }
        saved.push(name);
    }
    if saved.len() < 2 {
        return None;
    }
    let mut result = json!({});
    let mut matched = 0;
    for group in ["required", "optional"] {
        let Some(map) = schema[group].as_object() else {
            continue;
        };
        let mut names = Vec::new();
        for &name in &saved {
            if map.get(name).is_some_and(prompt::widget) {
                names.push(name);
            }
        }
        if names.len() != map.values().filter(|s| prompt::widget(s)).count() {
            return None;
        }
        matched += names.len();
        result[group] = json!(names);
    }
    (matched == saved.len()).then_some(result)
}

/// old 为编辑前的键序。切换分支时只复用同名且仍有效的值，绝不把之前
/// 编码器的 CRF 按索引移给下一个完全无关的参数。
fn expand<'a>(
    schema: &'a V,
    order: &V,
    prefix: &str,
    node: &V,
    old: Option<&[String]>,
    out: &mut Vec<Field<'a>>,
) {
    let values = &node["widgets_values"];
    // 显式声明优先。根控件的端口可能有缺失，不能用它们推测后端顺序。
    let saved = if !prefix.is_empty() && !order.is_object() {
        saved_branch_order(node, schema, prefix).or_else(|| {
            // 紧凑画布可能不含任何 widget 插口。For 模式的起点和上限都是
            // 整数，按字母排序的目录里两者会颠倒，值类型也无法校正。
            let names = ["start_iteration_index", "max_iteration", "step"];
            (node["type"] == "StartLoop"
                && prefix == "mode."
                && schema["required"].as_object().is_some_and(|m| m.len() == 3)
                && names.iter().all(|k| schema["required"][*k][0] == "INT"))
            .then(|| json!({"required":names}))
        })
    } else {
        None
    };
    let order = saved.as_ref().unwrap_or(order);
    for (key, s) in prompt::ordered_fields(schema, order) {
        if !prompt::widget(s) {
            continue;
        }
        let name = format!("{prefix}{key}");
        let v = if values.is_object() {
            values.get(&name)
        } else if let Some(keys) = old {
            keys.iter()
                .position(|n| n == &name)
                .and_then(|i| values.get(i))
        } else {
            values.get(out.len())
        };
        let opts = prompt::options(s);
        let v = v
            .filter(|v| old.is_none() || opts.is_empty() || opts.iter().any(|o| choice(s, o) == *v))
            .cloned()
            .unwrap_or_else(|| initial(s));
        let branch = if s[0] == TYPE {
            opts.iter().find(|o| o["key"] == v)
        } else {
            None
        };
        out.push(Field {
            name: name.clone(),
            spec: s,
            value: v,
        });
        if let Some(selected) = branch {
            expand(
                &selected["inputs"],
                &selected["input_order"],
                &format!("{name}."),
                node,
                old,
                out,
            );
        }
    }
}
pub fn layout<'a>(node: &V, meta: &'a V) -> Vec<(String, &'a V)> {
    let mut out = vec![];
    expand(
        &meta["input"],
        &meta["input_order"],
        "",
        node,
        None,
        &mut out,
    );
    out.into_iter()
        .map(|field| (field.name, field.spec))
        .collect()
}
/// 参考图只提供尺寸，不能和主输入共用 MatchType 模板，也不占控件值数组。
/// 核对完整分支声明，避免对同名插件或缺少该选项的旧目录凭空补口。
pub(crate) fn resize_schema(meta: &V) -> bool {
    let mode = prompt::spec(meta, "resize_type");
    mode[0] == TYPE
        && prompt::options(mode).iter().any(|opt| {
            opt["key"] == "match size" && opt["inputs"]["required"]["match"][0] == "IMAGE,MASK"
        })
}

/// LiteGraph 切换到 match size 后把参考端口放在模式和裁剪控件之间。
/// 同时搬移旧槽映射，保留尾部插槽的普通连线和悬空线。
fn arrange_reference(ports: &mut Vec<V>, mapping: &mut [Option<usize>]) {
    if !ports.iter().any(|p| p["name"] == "resize_type.match") {
        ports.push(json!({"name":"resize_type.match","type":"IMAGE,MASK","link":null}));
    }
    arrange(ports, mapping, |p| match text(&p["name"]) {
        "input" => 0,
        "resize_type" => 1,
        "resize_type.match" => 2,
        "resize_type.crop" => 3,
        _ => 4,
    });
}

/// 在已过滤的输入序列上做稳定排序，并把“旧槽到过滤后槽”的映射合成为
/// “旧槽到最终槽”。调用方给相同优先级的普通输入仍保留原先相对顺序。
fn arrange(ports: &mut Vec<V>, mapping: &mut [Option<usize>], rank: impl Fn(&V) -> usize) {
    let mut order: Vec<_> = ports.drain(..).enumerate().collect();
    order.sort_by_key(|(_, p)| rank(p));
    let mut positions = vec![0; order.len()];
    for (old, port) in order {
        positions[old] = ports.len();
        ports.push(port);
    }
    for slot in mapping.iter_mut().flatten() {
        *slot = positions[*slot];
    }
}

/// 在节点副本上重建，返回每个旧输入的目标槽号。调用者必须同步图中的接线，
/// 新建且没有接线的节点可直接丢弃映射。
pub fn rebuild(node: &mut V, meta: &V, old: &[String]) -> Result<Vec<Option<usize>>> {
    let mut out = vec![];
    expand(
        &meta["input"],
        &meta["input_order"],
        "",
        node,
        Some(old),
        &mut out,
    );
    // 同时清除已消失的具名字段，防止重开时前端恢复旧分支。
    // 只处理之前识别过的键，插件自行保存的扩展数据必须原样留下。
    if let Some(named) = node["widgets_values_named"].as_object_mut() {
        named.retain(|k, _| !old.contains(k) || out.iter().any(|f| f.name == *k));
    }
    if node["widgets_values"].is_object() {
        for k in old {
            if !out.iter().any(|f| f.name == *k) {
                node["widgets_values"].as_object_mut().unwrap().remove(k);
            }
        }
        for f in &out {
            node["widgets_values"][&f.name] = f.value.clone();
        }
    } else {
        let tail = list(&node["widgets_values"])
            .iter()
            .skip(old.len())
            .cloned();
        node["widgets_values"] =
            V::Array(out.iter().map(|f| f.value.clone()).chain(tail).collect());
    }
    // StartLoop 的 List 分支增加数据插口而非值控件。必须单独映射，
    // 否则会把 mode.list 当成旧分支遗留输入，或者挤掉缓存开关。
    let loop_start = node["type"] == "StartLoop" && crate::graph::loop_ports::start_schema(meta);
    let list_mode = loop_start && out.iter().any(|f| f.name == "mode" && f.value == "List");
    let resize = node["type"] == "ResizeImageMaskNode" && resize_schema(meta);
    let talk = node["type"] == talk::CLASS && talk::schema(meta);
    let ultra = node["type"] == ultratex::CLASS && ultratex::schema(meta);
    let extra = ultra
        && out
            .iter()
            .any(|f| f.name == "extra_views" && f.value == "on");
    let duet = talk
        && out
            .iter()
            .any(|f| f.name == "mode" && f.value == "two_speakers");
    let reference = resize
        && out
            .iter()
            .any(|f| f.name == "resize_type" && f.value == "match size");
    let previous = list(&node["inputs"]);
    // 普通输入保持相对顺序。不能单按名字回查，插件可能提供同名端口。
    let mut mapping = Vec::with_capacity(previous.len());
    let mut inputs = Vec::new();
    for p in previous {
        let name = text(&p["name"]);
        let unused = (old.iter().any(|k| k == name) && !out.iter().any(|f| f.name == name))
            || (loop_start && name == "mode.list" && !list_mode)
            || (resize && name == "resize_type.match" && !reference)
            || (ultra && !extra && ultratex::index(name).is_some())
            || (talk && !duet && talk::port(name));
        ensure!(
            p["link"].is_null() || !unused,
            "请先断开受动态选项影响的输入连线"
        );
        mapping.push((!unused).then_some(inputs.len()));
        if !unused {
            inputs.push(p.clone());
        }
    }
    for f in out {
        if !inputs.iter().any(|p| p["name"] == f.name) {
            let kind = if f.spec[0].is_array() {
                "COMBO"
            } else {
                text(&f.spec[0])
            };
            inputs.push(json!({"name":f.name,"type":kind,"link":null,"widget":{"name":f.name}}));
        }
    }
    if loop_start {
        crate::graph::loop_ports::arrange(&mut inputs, &mut mapping, list_mode);
    }
    if reference {
        arrange_reference(&mut inputs, &mut mapping);
    }
    if duet {
        talk::arrange_ports(&mut inputs, &mut mapping);
    }
    if extra {
        ultratex::arrange_ports(&mut inputs, &mut mapping);
    }
    node["inputs"] = V::Array(inputs);
    Ok(mapping)
}

/// 两类连线共用槽号。先在副本中重排所有受影响的终点，任一端点随分支
/// 消失都放弃整次编辑，避免删掉其它节点的接线或把它接到新参数上。
pub fn changed(graph: &V, idx: usize, mut node: V, meta: &V, old: &[String]) -> Result<V> {
    use crate::graph::{port, set_slot, slot};
    // 普通布尔开关不切换分支。原版重存文件可能省略未连接的 widget，
    // 此时切换缓存等选项不应凭空补口，也不应重排现有的连线编号。
    let before = &graph["nodes"][idx];
    let mut flag = false;
    let only_flags = old.iter().enumerate().all(|(i, k)| {
        let prior = prompt::value(&before["widgets_values"], i, k);
        let next = prompt::value(&node["widgets_values"], i, k);
        if prior == next {
            return true;
        }
        flag = true;
        prior.is_boolean() && crate::controls::toggleable(before, meta, k, &next)
    });
    if flag && only_flags {
        prompt::sync_fields(&mut node, old);
        let mut next = graph.clone();
        next["nodes"][idx] = node;
        return Ok(next);
    }
    let map = rebuild(&mut node, meta, old)?;
    prompt::sync_named(&mut node, meta);
    let mut next = graph.clone();
    let id = &node["id"];
    if map.iter().enumerate().any(|(i, j)| *j != Some(i)) {
        let target = |i: usize| map.get(i).copied().flatten();
        crate::routes::floating::remap_slots(&mut next, id, false, target)?;
        for edge in next
            .get_mut("links")
            .and_then(V::as_array_mut)
            .into_iter()
            .flatten()
        {
            if slot(edge, 3) == id {
                let i = port(edge, 4)?;
                let j = target(i).context("请先断开受动态选项影响的输入连线")?;
                if i != j {
                    set_slot(edge, 4, json!(j));
                }
            }
        }
    }
    next["nodes"][idx] = node;
    Ok(next)
}

#[cfg(test)]
mod resize_tests;
