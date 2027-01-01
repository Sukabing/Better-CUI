//! 扩展版与固定版使用相同类名，甚至可能标注同一个插件版本。
//! 转换只识别已核对的端口与控件布局，不能单凭类名删除随机参数。
use super::*;

const INPUTS: [(&str, &str); 5] = [
    ("bypass_image", "IMAGE"),
    ("bypass_prompts", "STRING"),
    ("random_mode", "BOOLEAN"),
    ("random_count", "INT"),
    ("seed", "INT"),
];
pub(crate) const SELECTION: usize = 4;

#[derive(Clone, Copy)]
pub(crate) struct Plan {
    pub saved: usize,
    pub resize: bool,
}

/// 这里只检查根画布。子图外层可能仍引用被删掉的提升参数，不能孤立转换。
pub(crate) fn plan(doc: &V, idx: usize, m: &V) -> Result<Plan> {
    let n = &doc["nodes"][idx];
    let data = validate(n, &doc["links"], m)?;
    let saved = list(&data["selections"]).len();
    let resize = pair(&n["size"])[1] > 65536.;
    ensure!(!resize || n["size"].is_array(), "异常高度无法安全写回");
    Ok(Plan { saved, resize })
}

/// 两个版本共用的旁路输入和列表输出。只匹配已核对的端口，
/// 不能仅凭同一个类名认为额外三个随机控件可以插入或移除。
fn gallery_ports(m: &V) -> bool {
    let opt = &m["input"]["optional"];
    hidden(m)
        && opt.as_object().is_some_and(|o| o.len() == 2)
        && INPUTS[..2]
            .iter()
            .all(|&(k, t)| opt[k][0] == t && opt[k][1]["forceInput"] == true)
        && m["output"] == json!(["IMAGE", "STRING"])
        && m["output_name"] == json!(["images", "prompts"])
        && m["output_is_list"] == json!([true, true])
        && m["output_node"] == true
}

fn fixed_catalog(m: &V) -> bool {
    gallery_ports(m)
        && m["input"]["required"] == json!({})
        && m["input"]["hidden"]
            .as_object()
            .is_some_and(|o| o.len() == 1)
}

/// 转换和仅在执行图中抽取使用相同的控件、端口与索引检查。
pub(super) fn validate(n: &V, links: &V, m: &V) -> Result<V> {
    ensure!(
        mismatch(n, m) && fixed_catalog(m),
        "当前目录不是已验证的固定版图库"
    );
    let v = &n["widgets_values"];
    ensure!(
        names(n).is_some()
            && v[0] == true
            && v[1].is_u64()
            && v[2].is_u64()
            && list(v)[3..].iter().all(V::is_string)
            && v[10] == "",
        "无法确认扩展版图库的控件顺序"
    );
    if let Some(named) = n.get("widgets_values_named") {
        ensure!(
            named.as_object().is_some_and(|o| o.len() == EXTENDED.len())
                && EXTENDED.iter().enumerate().all(|(i, &k)| named[k] == v[i]),
            "具名控件与列表不一致"
        );
    }
    let ports = list(&n["inputs"]);
    ensure!(
        // PNG 可能只保留旁路端口。只有上方完整具名副本已经通过逐值
        // 核对时才接受精简形式，下方仍检查边表中是否有悬空随机输入。
        (ports.len() == INPUTS.len()
            || (ports.len() == 2
                && n["widgets_values_named"].is_object()
                && ports.iter().all(|p| p["widget"].is_null())))
            && ports
                .iter()
                .zip(INPUTS)
                .enumerate()
                .all(|(i, (p, (k, t)))| p["name"] == k
                    && p["type"] == t
                    && (i < 2 || p["widget"]["name"] == k))
            && list(&n["outputs"]).len() == 2
            && (0..2).all(|i| n["outputs"][i]["name"] == m["output_name"][i]
                && n["outputs"][i]["type"] == m["output"][i]),
        "无法确认图库端口顺序"
    );
    // 索引和边表可能不一致，两边任一处有引用都要保留原节点。
    ensure!(
        ports[2..].iter().all(|p| p["link"].is_null())
            && !list(links)
                .iter()
                .any(|l| key(slot(l, 3)) == key(&n["id"]) && !matches!(port(l, 4), Ok(0 | 1))),
        "请先检查随机参数的接线，转换不会自动断线"
    );
    for group in ["widget_ue_connectable", "input_ue_unconnectable"] {
        let settings = &n["properties"]["ue_properties"][group];
        ensure!(
            settings.is_null() || settings.as_object().is_some_and(|o| o.is_empty()),
            "请先核对自动连线插件的图库设置"
        );
    }
    decode(&v[SELECTION])
}

/// 重新验证确认时的文档和后端。只返回候选节点，由调用方一次写入撤销栈。
pub(crate) fn fixed(doc: &V, idx: usize, m: &V, raw: &V) -> Result<V> {
    ensure!(!draw::requested(&doc["nodes"][idx]), "请先关闭列表抽取");
    let plan = plan(doc, idx, m)?;
    let data = decode(raw)?;
    let items = list(&data["selections"]);
    ensure!(
        !items.is_empty()
            && items.iter().all(|e| !text(&e["prompt"]).trim().is_empty()
                || !text(&e["image_url"]).trim().is_empty()),
        "固定列表需要有效图片或提示词"
    );
    let mut n = doc["nodes"][idx].clone();
    n["inputs"].as_array_mut().unwrap().truncate(2);
    n["widgets_values"] = json!([raw, n["widgets_values"][5], ""]);
    if n.get("widgets_values_named").is_some() {
        n["widgets_values_named"] = json!({});
        crate::prompt::sync_named(&mut n, m);
    }
    if plan.resize {
        n["size"][1] = json!(938);
    }
    Ok(n)
}

/// 只对新节点补齐前端隐藏的七个位置。已保存的画布走 names()，
/// 不能在打开文件时重建输入端口，否则有可能改变已有连线的目标槽号。
pub(super) fn initialize_extended(n: &mut V, m: &V) {
    use crate::prompt;
    if !gallery_ports(m)
        || !prompt::fields(m)
            .filter(|(_, s)| prompt::widget(s))
            .map(|(name, s)| (name.as_str(), text(&s[0])))
            .eq(INPUTS[2..].iter().copied())
        || list(&n["inputs"]).len() != INPUTS.len()
        || !m["input"]["hidden"].as_object().is_some_and(|o| {
            o.iter().all(|(k, s)| {
                (EXTENDED[4..10].contains(&k.as_str()) && s[0] == "STRING")
                    || (k == "execution_graph" && s == "DYNPROMPT")
                    || (k == "unique_id" && s == "UNIQUE_ID")
            })
        })
    {
        return;
    }
    let v = &n["widgets_values"];
    if list(v).len() != 4
        || !v[0].is_boolean()
        || !v[1].is_u64()
        || !v[2].is_u64()
        || !v[3].is_string()
    {
        return;
    }
    let default = |key: &str, fallback: &str| {
        let value = &m["input"]["hidden"][key][1]["default"];
        json!(value.as_str().unwrap_or(fallback))
    };
    // 旧目录可能没有 input_order，原版先放旁路插座。只对上述精确形状重排。
    n["inputs"]
        .as_array_mut()
        .unwrap()
        .sort_by_key(|p| INPUTS.iter().position(|(name, _)| p["name"] == *name));
    n["widgets_values"].as_array_mut().unwrap().extend([
        default("selection_data", "{}"),
        default(
            "filter_data",
            r#"{"startTime":null,"endTime":null,"startPage":null}"#,
        ),
        default("search_query", ""),
        default("search_rating", "general"),
        default("search_categories", "[]"),
        default("source", "danbooru"),
        json!(""),
    ]);
    finish_extended(n);
}

fn finish_extended(n: &mut V) {
    n["size"] = json!([780, 938]);
    n["widgets_values_named"] = json!({});
    crate::prompt::sync_named(n, &V::Null);
}

fn add_random_ports(n: &mut V) {
    for (name, kind) in &INPUTS[2..] {
        n["inputs"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":name,"type":kind,"widget":{"name":name},"link":null}));
    }
}

/// API 不携带控件顺序和种子策略。只恢复形状完整的扩展版，采用固定种子，
/// 使历史中的同一参数可重放。编译时仍使用当前真实目录判断是否支持随机模式。
/// 这里仅构造新文档，绝不请求站点或把选图列表当作随机开关。
pub(crate) fn prepare_api(n: &mut V, m: &V, input: &V) -> Result<()> {
    let fixed = fixed_catalog(m);
    let extended = !fixed
        && gallery_ports(m)
        && list(&n["widgets_values"]).len() == EXTENDED.len()
        && names(n).is_some()
        && n["widgets_values_named"].is_object();
    if !fixed && !extended {
        // 其他同名插件交给通用映射器逐个检查字段。
        return Ok(());
    }
    if EXTENDED[..3].iter().all(|k| input.get(*k).is_none()) {
        if extended {
            // 旧版的 API 没有随机字段。即使新插件默认启用随机，也只能按
            // 固定列表恢复，不能用默认值改变用户原先选定的内容或访问站点。
            ensure!(
                input
                    .as_object()
                    .is_some_and(|obj| obj.keys().all(|k| BASIC.contains(&k.as_str())
                        || matches!(k.as_str(), "bypass_image" | "bypass_prompts"))),
                "无法识别固定版图库参数"
            );
            decode(&input["selection_data"])?;
            n["widgets_values"][0] = json!(false);
            n["widgets_values"][3] = json!("fixed");
        }
        return Ok(());
    }
    // 数组由 API 导入器统一校验上游节点和类型，接线时本地控件值不进入 prompt。
    let field = |key: &str, valid: fn(&V) -> bool| {
        let v = &input[key];
        valid(v) || v.is_array()
    };
    ensure!(
        field("random_mode", V::is_boolean)
            && field("random_count", V::is_u64)
            && field("seed", V::is_u64)
            && EXTENDED[4..10].iter().all(|k| input[*k].is_string())
            && input["danbooru_gallery_widget"] == ""
            && input.get("control_after_generate").is_none(),
        "扩展图库参数缺失或格式不符，无法还原随机控件"
    );
    // 旧版页面曾把分类列表写入 selection_data。保留这个已知异常值以便
    // 对照和修复，不能推断原选择、清空列表或将分类当成提示词。实际编译、
    // 抽取和固定列表转换仍须通过 decode，其他无效内容仍拒绝导入。
    if input["selection_data"] != "artist,copyright,character,general" {
        decode(&input["selection_data"])?;
    }
    if fixed {
        // 固定版没有随机控件的默认值。接线被手动移除时默认固定模式，
        // 不应因断开来自上游的随机开关而意外触发新的站点搜索。
        add_random_ports(n);
        n["widgets_values"] = json!([
            false, 1, 0, "fixed", "{}", "{}", "", "general", "[]", "danbooru", ""
        ]);
    } else {
        // 有匹配目录时保留端口声明的本地默认值。configure 随后填入字面值，
        // 接线由导入器在全部节点创建后建立。
        n["widgets_values"][3] = json!("fixed");
    }
    finish_extended(n);
    Ok(())
}

/// 仅在隔离测量入口使用内置示例生成扩展控件，不加载用户的搜索词或媒体。
pub(crate) fn sample(n: &mut V) {
    let filter = n["widgets_values"][1].clone();
    n["widgets_values"] = json!([
        true,
        2,
        42,
        "randomize",
        "{}",
        filter,
        "",
        "general",
        "[]",
        "danbooru",
        ""
    ]);
    add_random_ports(n);
    n["widgets_values_named"] = json!({});
    crate::prompt::sync_named(n, &V::Null);
}

#[cfg(test)]
#[path = "extended_tests.rs"]
pub(super) mod tests;
