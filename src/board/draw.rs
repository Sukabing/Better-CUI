//! 固定版后端的可选兼容模式。只在用户明确启用后，将候选列表中的部分条目
//! 写入本次执行图。画布继续保留全部候选、原随机控件和策略，读取时不访问站点。
use super::*;

pub(crate) mod receipt;

const KEY: &str = "better_cui_gallery_draw";
const VERSION: &str = "list-v1";

/// 仅当输出索引与边表都排除图片消费者时，才可省略图片地址。
/// 即使只执行部分输出，也保守检查整图，避免历史恢复时出现缺图的分支。
pub(super) fn prompts_only(n: &V, links: &V) -> bool {
    let images = &n["outputs"][0]["links"];
    if !(images.is_null() || images.as_array().is_some_and(Vec::is_empty)) {
        return false;
    }
    let mut prompts = false;
    for edge in list(links)
        .iter()
        .filter(|l| key(slot(l, 1)) == key(&n["id"]))
    {
        if !matches!(port(edge, 2), Ok(1)) {
            return false;
        }
        prompts = true;
    }
    prompts
}

pub(crate) fn requested(n: &V) -> bool {
    n["type"] == CLASS && n["properties"].get(KEY).is_some()
}

/// 一次确认只携带本次选定的候选和搜索设置。种子、数量、接线都由
/// jobs::Batch 的原始快照提供，后续排队不能把种子重置为首轮值。
pub(crate) struct Page {
    idx: usize,
    settings: [V; 6],
}

impl Page {
    /// node 为经确认的临时节点，校验后只截取第 5 到第 10 个控件。
    pub(crate) fn capture(idx: usize, node: &V, links: &V, meta: &V) -> Result<Self> {
        resolve(node, links, meta, true)?;
        Ok(Self {
            idx,
            settings: std::array::from_fn(|i| node["widgets_values"][i + 4].clone()),
        })
    }

    /// 仅用于与构造时同一批次的完整文档副本。按索引写入，绝不替换标签页原件。
    pub(crate) fn apply(&self, doc: &mut V) {
        let n = &mut doc["nodes"][self.idx];
        n["properties"][KEY] = json!(VERSION);
        for (i, v) in self.settings.iter().enumerate() {
            n["widgets_values"][i + 4] = v.clone();
            if n["widgets_values_named"].is_object() {
                n["widgets_values_named"][EXTENDED[i + 4]] = v.clone();
            }
        }
    }
}

/// 抽取时既不做站点搜索也不切换后端随机模式。两个编辑入口共用此规则，
/// 避免在画布上误关插件的开关而让属性面板仍显示可抽取。
pub(crate) fn inactive_field(field: &str) -> bool {
    matches!(field, "random_mode" | "search_query" | "source")
}

/// 打开模式允许列表暂时为空，便于进入选图器。撤销或关闭不移除用户添加的候选。
pub(crate) fn toggle(doc: &V, idx: usize, meta: &V) -> Result<V> {
    let mut node = doc["nodes"][idx].clone();
    if requested(&node) {
        node["properties"]
            .as_object_mut()
            .context("图库属性无效")?
            .remove(KEY);
    } else {
        conversion::plan(doc, idx, meta)?;
        ensure!(
            node["properties"].is_null() || node["properties"].is_object(),
            "图库属性无效"
        );
        node["properties"][KEY] = json!(VERSION);
    }
    Ok(node)
}

/// 使用固定的 SplitMix64 序列，避免库升级、系统位宽改变同一份工作流的抽取结果。
/// 拒绝不能等分的低端范围，再进行部分 Fisher-Yates 洗牌。每个列表位置最多出现一次。
pub(super) fn indices(mut seed: u64, count: usize, len: usize) -> Vec<usize> {
    let mut order: Vec<_> = (0..len).collect();
    for i in 0..count {
        let range = (len - i) as u64;
        let threshold = range.wrapping_neg() % range;
        loop {
            seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = seed;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^= z >> 31;
            if z >= threshold {
                order.swap(i, i + (z % range) as usize);
                break;
            }
        }
    }
    order.truncate(count);
    order
}

/// 运行确认和最终抽取必须识别同一组策略。异常工作流应在访问站点前就给出原因，
/// 不能等候选返回后才发现这个批次无法推进种子。
pub(super) fn seed_policy(value: &V) -> Result<&'static str> {
    match text(value) {
        "fixed" => Ok("固定"),
        "increment" => Ok("递增"),
        "decrement" => Ok("递减"),
        "randomize" => Ok("随机更新"),
        _ => anyhow::bail!("不支持的图库种子策略"),
    }
}

pub(super) fn choose(n: &V, data: &V) -> Result<Vec<usize>> {
    let values = &n["widgets_values"];
    ensure!(
        n["properties"][KEY] == VERSION,
        "未知的图库抽取模式，请先关闭列表抽取"
    );
    let count = values[1]
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .context("抽取数量应为正整数")?;
    let seed = values[2].as_u64().context("种子应为非负整数")?;
    seed_policy(&values[3])?;
    let items = list(&data["selections"]);
    ensure!(
        count > 0 && count <= items.len(),
        "候选 {} 项，无法抽取 {count} 项，请补充候选或调整数量",
        items.len()
    );
    // 整个候选列表都必须有效，不能让某个后续种子随机触发空提示词。
    ensure!(
        items
            .iter()
            .all(|e| !text(&e["prompt"]).trim().is_empty()
                || !text(&e["image_url"]).trim().is_empty()),
        "候选列表含空条目"
    );
    Ok(indices(seed, count, items.len()))
}

/// 重新核对原始端口和目标目录，不能因切换服务器而忽略接线或改用另一种随机语义。
pub(crate) fn resolve(n: &V, links: &V, m: &V, root: bool) -> Result<(V, Vec<usize>)> {
    ensure!(root, "列表抽取只支持根画布");
    let data = conversion::validate(n, links, m)?;
    let order = choose(n, &data)?;
    Ok((data, order))
}

pub(crate) fn preview(n: &V, links: &V, m: &V, root: bool) -> Result<String> {
    let (data, order) = resolve(n, links, m, root)?;
    let mut labels = order
        .iter()
        .take(8)
        .map(|i| (i + 1).to_string())
        .collect::<Vec<_>>()
        .join("、");
    if order.len() > 8 {
        labels.push('…');
    }
    Ok(format!(
        "候选 {} 项 · 本次抽取 {} 项\n列表序号  {labels}",
        list(&data["selections"]).len(),
        order.len()
    ))
}

pub(crate) fn apply(n: &V, links: &V, m: &V, root: bool, input: &mut V) -> Result<()> {
    let (mut data, order) = resolve(n, links, m, root)?;
    check_inputs(n, input)?;
    let mut candidates = data["selections"].take();
    data["selections"] = V::Array(order.into_iter().map(|i| candidates[i].take()).collect());
    input["selection_data"] = V::String(data.to_string());
    Ok(())
}

/// 预检和最终提交都要求输入映射与界面值一致。只允许普通旁路输入另行接线。
pub(super) fn check_inputs(n: &V, input: &V) -> Result<()> {
    for name in ["random_mode", "random_count", "seed", "selection_data"] {
        let pos = EXTENDED.iter().position(|&k| k == name).unwrap();
        ensure!(
            input[name] == n["widgets_values"][pos],
            "抽取参数 {name} 已被替换"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn board_draw_sequence() {
        assert_eq!(indices(0, 4, 10), [5, 1, 9, 7]);
        for seed in [0, 1, 42, u64::MAX] {
            for len in 1..48 {
                let mut all = indices(seed, len, len);
                assert_eq!(indices(seed, len / 2, len), all[..len / 2]);
                all.sort_unstable();
                assert_eq!(all, (0..len).collect::<Vec<_>>());
            }
        }
    }
    #[test]
    fn board_draw_prompt_needs_no_image_consumers() {
        let mut n = json!({"id":1,"outputs":[{"links":null},{"links":[2]}]});
        let mut links = json!([[2, 1, 1, 9, 0, "STRING"]]);
        assert!(prompts_only(&n, &links));
        assert!(!prompts_only(&n, &json!([])));
        n["outputs"][0]["links"] = json!([3]);
        assert!(!prompts_only(&n, &links));
        n["outputs"][0]["links"] = json!([]);
        links
            .as_array_mut()
            .unwrap()
            .push(json!([3, 1, 0, 10, 0, "IMAGE"]));
        assert!(!prompts_only(&n, &links));
    }
}
