//! ComfyUI API JSON → 可编辑的 v0.4 画布。API 记录的是展开后的执行节点，
//! 不包含子图定义、分组、几何分线点和视口。按数据依赖重新排列，不能推测旧布局。
//! 全程在新文档中构建，失败时调用方保留原标签和历史。
use crate::{graph::*, prompt};
use anyhow::{Context, Result, ensure};
use serde_json::{Value as V, json};
use std::collections::{HashMap, HashSet, VecDeque};

/// 工作流也允许携带扩展元数据。已有 nodes 数组的文件始终沿用画布解析器。
pub fn is_api(data: &V) -> bool {
    data.as_object().is_some_and(|m| {
        m.values()
            .all(|n| n["class_type"].is_string() && n["inputs"].is_object())
    })
}

/// 浏览器先枚举数组下标形式的键。子图实例路径被扁平化成字符串，
/// 先保留所有普通 ID，避免 2:6 和实际存在的 2_6 指向同一节点。
fn number(id: &str) -> Option<u64> {
    id.parse::<u64>()
        .ok()
        .filter(|n| *n <= 9_007_199_254_740_991 && n.to_string() == id)
}

fn literal(value: &V) -> &V {
    value.get("__value__").unwrap_or(value)
}

/// 未安装的类型也能保留标题、基础控件与边。只推断实际被引用的输出槽，
/// 不伪造目录声明，编译仍会报告缺少节点。数组包装表示字面值而非连线。
fn placeholder(entry: &V, outputs: usize) -> V {
    let mut n = json!({"type":entry["class_type"],"inputs":[],"outputs":[],"flags":{},"mode":0,
        "properties":{"better_cui_api_placeholder":true},"widgets_values":[],"widgets_values_named":{}});
    for (name, v) in entry["inputs"].as_object().unwrap() {
        if v.is_array() {
            n["inputs"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":name,"link":null,"type":"*"}));
        } else {
            n["widgets_values"]
                .as_array_mut()
                .unwrap()
                .push(literal(v).clone());
            n["widgets_values_named"][name] = literal(v).clone();
        }
    }
    // 特定缺失插件已有经过验证的离线控件。只恢复位置和 widget 标记，
    // 输出仍按实际引用数推断，不能给未安装的插件添加执行能力。
    if let Some(form) = crate::saved_widgets::api_form(&n) {
        n = form;
    }
    for i in 0..outputs {
        n["outputs"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":format!("输出 {}",i+1),"type":"*","links":[],"slot_index":i}));
    }
    n["size"] = json!([
        285,
        54 + 24 * outputs.max(entry["inputs"].as_object().unwrap().len())
    ]);
    n
}

/// 按控件名写回数组或对象，不把连接覆盖的控件默认值写成 [节点, 插槽]。
/// 动态组合的第二层参数依赖第一层选项，必须等分支稳定后才解析接线。
fn configure(n: &mut V, m: &V, input: &V) -> Result<()> {
    let normalized = crate::vhs::load::api_values(n, m, input)?;
    let input = normalized.as_ref();
    if n["type"] == crate::board::CLASS {
        crate::board::conversion::prepare_api(n, m, input)?;
    }
    let old = n.clone();
    for round in 0..=16 {
        let keys = prompt::names(n, m);
        for (i, name) in keys.iter().enumerate() {
            if let Some(v) = input.get(name).filter(|v| !v.is_array()) {
                let value =
                    crate::extensions::restore_literal(text(&n["type"]), name, literal(v).clone());
                let values = &mut n["widgets_values"];
                if values.is_object() {
                    values[name] = value;
                } else {
                    let a = values.as_array_mut().context("控件表不是数组或对象")?;
                    if i >= a.len() {
                        a.resize(i + 1, V::Null);
                    }
                    a[i] = value;
                }
            }
        }
        if round == 0 {
            crate::vhs::changed(n, m, &old)?;
        }
        if crate::dynamic::enabled(m) {
            crate::dynamic::rebuild(n, m, &keys)?;
        }
        if prompt::names(n, m) == keys {
            break;
        }
        ensure!(round < 16, "动态控件层数过多");
    }
    if crate::kj::multi(text(&n["type"])) && input["inputcount"].is_number() {
        let g = json!({"nodes":[n],"links":[]});
        if let Some(mut updated) = crate::kj::update(&g, 0, m)? {
            *n = updated["nodes"][0].take();
        }
    }
    // ImpactSwitch 的 input2 及之后的插槽由前端在接线时追加，不在
    // object_info 中。保留 select 等控件原位置，最后留一个可接入空位。
    if n["type"] == crate::impact::SWITCH && prompt::spec(m, "input1")[0] == "*" {
        let max = input
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, v)| v.is_array())
            .filter_map(|(k, _)| k.strip_prefix("input")?.parse::<usize>().ok())
            .max()
            .unwrap_or(0);
        ensure!(max <= 4096, "开关输入数量超出范围");
        let ports = n["inputs"].as_array_mut().unwrap();
        let mut names: HashSet<_> = ports.iter().map(|p| key(&p["name"])).collect();
        for i in 2..=max + 1 {
            let name = format!("input{i}");
            if names.insert(name.clone()) {
                ports.push(json!({"name":name,"type":"*","link":null}));
            }
        }
    }
    if n["type"] == crate::extensions::COMBINER {
        crate::models::stack::restore(n, input)?;
    }
    crate::autogrow::restore(n, m, input);
    branch::restore(n, input)?;
    crate::moss::refresh(n, m, false);
    prompt::sync_named(n, m);
    let keys = prompt::names(n, m);
    // 旧版 ShowText 把上次显示的文字保存为 text_0、text_1 等。仅接受
    // 连续编号和实际接线，按数字顺序还原只读预览。重新提交只保留 text 边。
    let show = n["type"] == crate::extensions::SHOW
        && input["text"].is_array()
        && input.get("text_0").is_some()
        && prompt::spec(m, "text")[0] == "STRING"
        && prompt::spec(m, "text")[1]["forceInput"] == true;
    if show {
        let mut rows = vec![];
        for i in 0..input.as_object().unwrap().len() - 1 {
            let key = format!("text_{i}");
            let value = input
                .get(&key)
                .filter(|v| v.is_string())
                .context("ShowText 预览编号不连续或内容无效")?;
            rows.push(value);
        }
        n["widgets_values"] = json!([rows]);
    }
    for (name, v) in input.as_object().unwrap() {
        if v.is_array() || keys.contains(name) || show {
            continue;
        }
        // 旧版上传按钮也会写入 prompt。仅在图像或视频节点声明对应上传
        // 能力时还原第二槽，重编译时只发文件名，未知占位值仍明确报错。
        if name == "upload"
            && v == "image"
            && ((n["type"] == "LoadVideo"
                && keys == ["file"]
                && prompt::spec(m, "file")[1]["video_upload"] == true)
                || (n["type"] == "LoadImage"
                    && keys == ["image"]
                    && prompt::spec(m, "image")[1]["image_upload"] == true))
            && let Some(values) = n["widgets_values"].as_array_mut()
            && values.len() == 1
        {
            values.push(v.clone());
            continue;
        }
        // WeiLin 将前端编辑按钮作为第 5 个值保存，旧稿的 null 与新稿的
        // 空字符串必须分别保留。按钮没有 input 声明，也不能作为普通输入接线。
        if name == crate::impact::BUTTON && crate::impact::weilin(n) && (v.is_null() || v == "") {
            let values = n["widgets_values"].as_array_mut().unwrap();
            values.resize(5, V::Null);
            values[4] = v.clone();
            continue;
        }
        // 这两个字段由编译器根据节点类型重建，不对应普通控件。
        if (name == "compare_view"
            && n["type"] == "ImageCompare"
            && *v == json!({"__value__":["",""]}))
            || (name == crate::kj::BUTTON && crate::kj::multi(text(&n["type"])) && v.is_null())
        {
            continue;
        }
        anyhow::bail!("目录中找不到控件 {name}，请核对插件版本");
    }
    Ok(())
}

struct Edge<'a> {
    from: usize,
    slot: usize,
    to: usize,
    name: &'a str,
}

/// 拓扑顺序同时决定连线提交次序和画布列号。先处理源端再处理下游，
/// 使 MatchType 的真实类型可以逐段传播。循环依赖没有安全的执行顺序。
fn order(nodes: usize, edges: &[Edge<'_>]) -> Result<(Vec<usize>, Vec<usize>)> {
    let mut degrees = vec![0; nodes];
    let mut outgoing = vec![vec![]; nodes];
    let mut level = vec![0; nodes];
    for edge in edges {
        degrees[edge.to] += 1;
        outgoing[edge.from].push(edge.to);
    }
    let mut queue: VecDeque<_> = (0..nodes).filter(|i| degrees[*i] == 0).collect();
    let mut sequence = Vec::with_capacity(nodes);
    while let Some(i) = queue.pop_front() {
        sequence.push(i);
        for &next in &outgoing[i] {
            level[next] = level[next].max(level[i] + 1);
            degrees[next] -= 1;
            if degrees[next] == 0 {
                queue.push_back(next);
            }
        }
    }
    ensure!(sequence.len() == nodes, "API 图存在循环依赖");
    Ok((sequence, level))
}

fn arrange(doc: &mut V, catalog: &V, sequence: &[usize], level: &[usize]) -> Result<()> {
    let mut cols = vec![vec![]; level.iter().max().map_or(0, |n| n + 1)];
    for (order, &idx) in sequence.iter().enumerate() {
        doc["nodes"][idx]["order"] = json!(order);
        cols[level[idx]].push(idx);
    }
    // 原版留出 100 单位列间距和行间距，另计 30 单位标题。尺寸使用 CPU
    // 画布实际控件和预览区域，避免照搬浏览器小尺寸导致相邻预览重叠。
    // 多行文本、MOSS 等控件可以撑大默认节点。通过真实画布测量一次，
    // 让导入后的画面和另存再开的画面都按同一组尺寸避让。
    let rects = crate::canvas::Geometry::new(doc, catalog, &[]).rects;
    let mut x = 100.;
    for col in cols {
        let mut y = 130.;
        let mut width = 0f32;
        for i in col {
            let n = &mut doc["nodes"][i];
            let rect = rects[i];
            n["size"] = json!([rect.width(), rect.height() - 30.]);
            ensure!(
                x + rect.width() < 1e8 && y + rect.height() < 1e8,
                "API 画布超出坐标范围"
            );
            n["pos"] = json!([x, y]);
            width = width.max(rect.width());
            y += rect.height() + 100.;
        }
        x += width + 100.;
    }
    Ok(())
}

pub fn restore(api: &V, catalog: &V) -> Result<V> {
    restore_inner(api, catalog, None)
}

/// 历史的 outputs 按执行 ID（例如 2:6）索引。必须使用本次导入生成的
/// 真实编号，简单替换冒号会让同名节点 2_6 与 2:6 的结果互相覆盖。
pub(crate) fn restore_history(api: &V, catalog: &V, entry: &mut V) -> Result<V> {
    let mut ids = HashMap::new();
    let doc = restore_inner(api, catalog, Some(&mut ids))?;
    // API 历史恢复后只剩主图。执行异常的实例路径与输出必须使用同一份映射，
    // 否则 2:6 将无法定位，而未知的 2_6__ 可能误指向刚分配的节点。
    if let Some(messages) = entry
        .pointer_mut("/status/messages")
        .and_then(V::as_array_mut)
    {
        for message in messages {
            if message[0] == "execution_error"
                && let Some(node) = message.pointer_mut("/1/node_id")
                && !node.is_null()
            {
                *node = ids.get(&key(node)).map_or(V::Null, |id| json!(id));
            }
        }
    }
    if let Some(outputs) = entry.get_mut("outputs").and_then(V::as_object_mut) {
        // 丢弃无法关联到执行图的输出，防止错误预览附着到新生成的同号节点。
        *outputs = std::mem::take(outputs)
            .into_iter()
            .filter_map(|(id, v)| ids.remove(&id).map(|k| (k, v)))
            .collect();
    }
    Ok(doc)
}

/// 老版 LoRA Manager 的对象列表没有 __value__ 包装，长度恰为 2 时
/// 也不能按连线读取。只对已核对的字段和行类型补包装，不修改来源记录。
fn normalize_lora_lists(api: &V) -> std::borrow::Cow<'_, V> {
    let mut result = std::borrow::Cow::Borrowed(api);
    for (id, n) in api.as_object().unwrap() {
        let value = &n["inputs"]["loras"];
        if n["class_type"] == crate::extensions::LOADER
            && let Some(rows) = value.as_array()
            && rows.iter().all(|row| {
                row["name"].is_string()
                    && row["active"].is_boolean()
                    && ["strength", "clipStrength"]
                        .iter()
                        .all(|k| row[*k].is_number() || row[*k].is_string())
            })
        {
            result.to_mut()[id]["inputs"]["loras"] = crate::extensions::literal(value.clone());
        }
    }
    result
}

fn restore_inner(api: &V, catalog: &V, mut ids: Option<&mut HashMap<String, String>>) -> Result<V> {
    ensure!(is_api(api), "请提供 API 格式的节点表");
    ensure!(
        catalog.is_object(),
        "请先连接后端读取节点目录，或使用 --catalog 提供节点目录快照"
    );
    let api = normalize_lora_lists(api);
    let mut entries: Vec<_> = api.as_object().unwrap().iter().collect();
    entries.sort_by_key(|(id, _)| number(id).unwrap_or(u64::MAX).min(u32::MAX as u64));
    let index: HashMap<_, _> = entries
        .iter()
        .enumerate()
        .map(|(i, (id, _))| (id.as_str(), i))
        .collect();
    let mut reserved: HashSet<_> = entries
        .iter()
        .filter(|(id, _)| !id.contains(':'))
        .map(|(id, _)| (*id).clone())
        .collect();
    let mut edges = vec![];
    let mut counts = vec![0; entries.len()];
    for (to, (id, entry)) in entries.iter().enumerate() {
        ensure!(
            !id.is_empty() && !text(&entry["class_type"]).is_empty(),
            "API 节点编号或类型为空"
        );
        for (name, v) in entry["inputs"].as_object().unwrap() {
            let Some(pair) = v.as_array() else { continue };
            ensure!(
                pair.len() == 2 && (pair[0].is_string() || pair[0].is_u64()) && pair[1].is_u64(),
                "#{id} {name} 的连线格式无效"
            );
            let from = *index
                .get(key(&pair[0]).as_str())
                .with_context(|| format!("#{id} {name} 缺少上游节点"))?;
            let slot = usize::try_from(pair[1].as_u64().unwrap())?;
            ensure!(slot < 4096, "#{id} {name} 的输出序号超出范围");
            counts[from] = counts[from].max(slot + 1);
            edges.push(Edge {
                from,
                slot,
                to,
                name,
            });
        }
    }
    let (sequence, level) = order(entries.len(), &edges)?;
    let mut nodes = vec![];
    let mut last = 0;
    for (i, (id, entry)) in entries.iter().enumerate() {
        let class = text(&entry["class_type"]);
        let m = &catalog[class];
        let mut n = if m.is_object() {
            let mut n = prompt::create(class, m, [0., 0.]);
            configure(&mut n, m, &entry["inputs"]).with_context(|| format!("#{id} {class}"))?;
            n
        } else {
            placeholder(entry, counts[i])
        };
        n["id"] = if id.contains(':') {
            let mut name = id.replace(':', "_");
            while !reserved.insert(name.clone()) {
                name.push('_');
            }
            json!(name)
        } else if let Some(v) = number(id) {
            last = last.max(v);
            json!(v)
        } else {
            json!(id)
        };
        if let Some(ids) = ids.as_mut() {
            ids.insert((*id).clone(), key(&n["id"]));
        }
        if let Some(title) = entry["_meta"]["title"].as_str() {
            n["title"] = json!(title);
        }
        for field in ["cnr_id", "aux_id", "ver"] {
            if let Some(value) = entry["_meta"][field].as_str() {
                n["properties"][field] = json!(value);
            }
        }
        if matches!(class, "PrimitiveStringMultiline" | "CLIPTextEncode") {
            n["size"] = json!([400, 200]);
        }
        nodes.push(n);
    }
    let mut doc = json!({"version":0.4,"last_node_id":last,"last_link_id":0,"nodes":nodes,"links":[],"groups":[],"config":{},"extra":{}});
    // 每个输入只有一个来源。新图没有旧边，直接建立两端索引，避免逐条
    // 重新扫描整张图寻找可用编号。保留同层内原始节点和字段顺序。
    edges.sort_by_key(|e| level[e.to]);
    for (i, edge) in edges.iter().enumerate() {
        let Edge {
            from,
            slot,
            to,
            name,
        } = *edge;
        let source = &doc["nodes"][from];
        let dest = &doc["nodes"][to];
        let output = &source["outputs"][slot];
        let port = list(&dest["inputs"])
            .iter()
            .position(|p| p["name"] == name)
            .with_context(|| format!("#{} 找不到输入 {name}", entries[to].0))?;
        let ty = output["type"].clone();
        ensure!(
            output.is_object(),
            "#{} 输出槽 {slot} 不存在",
            entries[from].0
        );
        ensure!(
            compatible(text(&ty), text(&dest["inputs"][port]["type"])),
            "#{} 输入 {name} 与上游不兼容",
            entries[to].0
        );
        match_switch::check(dest, port, &ty)?;
        branch::check(dest, port, &ty)?;
        let id = json!(i + 1);
        let link = json!([id, source["id"], slot, dest["id"], port, ty]);
        doc["links"].as_array_mut().unwrap().push(link);
        doc["nodes"][from]["outputs"][slot]["links"]
            .as_array_mut()
            .context("无效输出索引")?
            .push(id.clone());
        attach_input(&mut doc, (Some(to), port), id, ty);
    }
    doc["last_link_id"] = json!(edges.len());
    verify_links(&doc)?;
    arrange(&mut doc, catalog, &sequence, &level)?;
    validate(doc)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod png_history;
