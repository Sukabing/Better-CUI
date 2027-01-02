//! 历史只读复核。执行图中的选中项、入队画布的候选和运行后文字回执是三个
//! 不同来源。只传回不含提示词、图片地址和查询条件的摘要，不改变种子或缓存。
use super::*;
use crate::extensions::{SHOW, display_item};
use std::fmt::Write as _;

struct Draw {
    data: V,
    order: Vec<usize>,
    seed: u64,
    source: &'static str,
}

fn canvas<'a>(doc: &'a V, id: &str) -> Option<&'a V> {
    let mut found = list(&doc["nodes"])
        .iter()
        .filter(|n| (n["id"].is_string() || n["id"].is_u64()) && key(&n["id"]) == id);
    let node = found.next()?;
    found.next().is_none().then_some(node)
}

impl Draw {
    /// 配对版与同名第三方节点都能留下这组字段。仅说明用本地算法推算的结果，
    /// 即使文字相同也不能反推第三方节点选中了哪张图片。
    fn random(input: &V) -> Result<Self> {
        let seed = input["seed"].as_u64().context("种子为外接输入或缺失")?;
        let count = input["random_count"]
            .as_u64()
            .filter(|&n| (1..=posts::LIMIT as u64).contains(&n))
            .context("抽取数量为外接输入或超出范围")? as usize;
        let data = decode(&input["selection_data"])?;
        let len = list(&data["selections"]).len();
        ensure!(len != 0, "种子 {seed} · 未保存候选，无法重算");
        ensure!(len >= count, "候选不足，无法重算");
        Ok(Self {
            data,
            order: indices(seed, count, len),
            seed,
            source: "执行参数 · list-v1 推算",
        })
    }

    /// 固定版收到的是已经抽好的列表。只允许带显式 list-v1 标识的入队快照作为
    /// 候选来源，绝不从已选子集再次抽取。核对完整条目，区分同提示词的不同图片。
    fn fixed(doc: &V, id: &str, input: &V) -> Result<Self> {
        let n = canvas(doc, id)
            .filter(|n| requested(n))
            .context("固定列表或缺少抽取快照")?;
        let values = &n["widgets_values"];
        ensure!(names(n).is_some() && values[0] == true, "无法识别抽取快照");
        if let Some(named) = n.get("widgets_values_named") {
            ensure!(
                EXTENDED
                    .iter()
                    .enumerate()
                    .all(|(i, &k)| named[k] == values[i]),
                "抽取快照与具名参数冲突"
            );
        }
        let data = decode(&values[4])?;
        let order = choose(n, &data)?;
        let sent = decode(&input["selection_data"])?;
        let same = list(&sent["selections"])
            .iter()
            .eq(order.iter().map(|&i| &data["selections"][i]));
        Ok(Self {
            data,
            order,
            seed: values[2].as_u64().context("缺少种子")?,
            source: if same {
                "画布 list-v1 · 与执行图选中项一致"
            } else {
                "画布 list-v1 · 与执行图选中项不同"
            },
        })
    }

    fn line(&self) -> String {
        let positions = self
            .order
            .iter()
            .take(40)
            .map(|i| (i + 1).to_string())
            .collect::<Vec<_>>()
            .join("、");
        format!(
            "{} · 种子 {} · {} 选 {} · 顺序 {}{}",
            self.source,
            self.seed,
            list(&self.data["selections"]).len(),
            self.order.len(),
            positions,
            if self.order.len() > 40 { "…" } else { "" }
        )
    }

    fn compare(&self, rows: &[V]) -> &'static str {
        if rows.len() != self.order.len() {
            return "与重算数量不同";
        }
        if rows
            .iter()
            .zip(&self.order)
            .all(|(v, &i)| display_item(v) == Some(text(&self.data["selections"][i]["prompt"])))
        {
            "与重算文字一致"
        } else {
            "与重算文字不同"
        }
    }
}

/// ShowText 位置值与具名值可能来自不同轮次。只对唯一回执逐字核对，保留
/// 空格和换行，不把两个不一致的旧值拼接、覆盖或当成本轮运行结果。
fn cached(node: &V, body: &str) -> String {
    let matches = |v: &V| match display_item(v) {
        Some(s) if s == body => "相同",
        Some(_) => "不同",
        None => "不可比",
    };
    let [value] = list(&node["widgets_values"]) else {
        return String::new();
    };
    let mut line = format!(" · 入队位置值{}", matches(value));
    let named = &node["widgets_values_named"];
    if named
        .as_object()
        .is_some_and(|o| o.len() == 1 && o.contains_key("text_0"))
    {
        let _ = write!(line, " · 具名值{}", matches(&named["text_0"]));
    }
    line
}

fn report(entry: &V, id: &str, input: &V) -> String {
    let prompt = &entry["prompt"];
    let doc = &prompt[3]["extra_pnginfo"]["workflow"];
    let draw = match input.get("random_mode") {
        None => Draw::fixed(doc, id, input),
        Some(V::Bool(true)) => Draw::random(input),
        Some(V::Bool(false)) => Err(anyhow::anyhow!("随机模式已关闭")),
        _ => Err(anyhow::anyhow!("随机开关为外接输入或无效")),
    };
    let mut line = format!(
        "图库 #{id} · {}",
        draw.as_ref()
            .map(Draw::line)
            .unwrap_or_else(|e| e.to_string())
    );
    let mut receipts = 0;
    for (dst, node) in prompt[2].as_object().into_iter().flatten() {
        let port = match text(&node["class_type"]) {
            SHOW => "text",
            "PreviewAny" => "source",
            _ => continue,
        };
        let edge = &node["inputs"][port];
        if list(edge).len() != 2 || edge[0] != id || edge[1] != 1 || !valid_node_id(dst) {
            continue;
        }
        let rows = list(&entry["outputs"][dst]["text"]);
        if rows.is_empty() || rows.iter().any(|v| display_item(v).is_none()) {
            continue;
        }
        receipts += 1;
        if receipts > 8 {
            line.push_str("\n仅显示前 8 份直连文字回执");
            break;
        }
        let _ = write!(line, "\n#{dst} 文字回执 {} 项", rows.len());
        if let Ok(d) = &draw {
            let _ = write!(line, " · {}", d.compare(rows));
        }
        if port == "text"
            && let [value] = rows
            && let Some(body) = display_item(value)
            && let Some(show) = canvas(doc, dst).filter(|n| n["type"] == SHOW)
        {
            line.push_str(&cached(show, body));
        }
    }
    if receipts == 0 {
        line.push_str("\n缺少可核对的直连文字回执");
    }
    line
}

fn valid_node_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_digit() || b == b':')
}

/// 任务 ID 须同时匹配历史表键和排队元组。故障或部分结果可以核对，不能
/// 将没有触达的分支标为已执行。限制长工作流中的扫描次数和界面排版量。
pub(crate) fn summarize(history: &V, task: &str) -> Result<String> {
    let entry = &history[task];
    let prompt = &entry["prompt"];
    ensure!(prompt[1] == task, "历史已过期或任务编号不一致");
    let api = prompt[2].as_object().context("任务缺少执行图")?;
    let mut lines = Vec::new();
    for (id, n) in api.iter().filter(|(_, n)| n["class_type"] == CLASS) {
        if lines.len() == 16 {
            lines.push("仅显示前 16 个图库节点".into());
            break;
        }
        lines.push(if valid_node_id(id) {
            report(entry, id, &n["inputs"])
        } else {
            "无法识别图库节点编号".into()
        });
    }
    ensure!(
        !lines.is_empty(),
        "该任务的执行图中没有 DanbooruGalleryNode"
    );
    Ok(lines.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Result<V> {
        let doc: V = serde_json::from_str(include_str!("../../../examples/board-draw.json"))?;
        let data = decode(&doc["nodes"][0]["widgets_values"][4])?;
        let selected = &data["selections"][1];
        let input = json!({"selections":[selected]}).to_string();
        Ok(json!({"t":{
            "prompt":[0,"t",{
                "1":{"class_type":CLASS,"inputs":{"selection_data":input}},
                "3":{"class_type":"PreviewAny","inputs":{"source":["1",1]}}
            },{"extra_pnginfo":{"workflow":doc}}],
            "outputs":{"3":{"text":[selected["prompt"]]}}
        }}))
    }

    #[test]
    fn draw_receipt_checks_identity_separately_from_text() -> Result<()> {
        let mut h = fixture()?;
        let before = h.clone();
        let s = summarize(&h, "t")?;
        assert_eq!(h, before);
        assert!(s.contains("与执行图选中项一致") && s.contains("种子 42 · 2 选 1 · 顺序 2"));
        assert!(s.contains("与重算文字一致") && !s.contains("绿叶") && !s.contains("fixture"));
        let raw = &mut h["t"]["prompt"][2]["1"]["inputs"]["selection_data"];
        let mut data = decode(raw)?;
        data["selections"][0]["post_id"] = json!("another");
        *raw = json!(data.to_string());
        let s = summarize(&h, "t")?;
        assert!(s.contains("与执行图选中项不同") && s.contains("与重算文字一致"));
        let node = &mut h["t"]["prompt"][3]["extra_pnginfo"]["workflow"]["nodes"][0];
        node["widgets_values_named"]["seed"] = json!(43);
        assert!(summarize(&h, "t")?.contains("具名参数冲突"));
        h["t"]["prompt"][1] = json!("other");
        assert!(summarize(&h, "t").is_err());
        Ok(())
    }

    #[test]
    fn draw_receipt_paired_order_and_missing_candidates() -> Result<()> {
        let mut h = fixture()?;
        let input = json!({"selections":[{"prompt":"A"},{"prompt":"B"}]}).to_string();
        h["t"]["prompt"][2]["1"]["inputs"] =
            json!({"random_mode":true,"random_count":2,"seed":42,"selection_data":input});
        h["t"]["outputs"]["3"]["text"] = json!(["B", ["A"]]);
        let s = summarize(&h, "t")?;
        assert!(
            s.contains("list-v1 推算") && s.contains("顺序 2、1") && s.contains("与重算文字一致")
        );
        h["t"]["outputs"]["3"]["text"] = json!(["B", "A "]);
        assert!(summarize(&h, "t")?.contains("与重算文字不同"));
        h["t"]["outputs"]["3"]["text"] = json!(["B"]);
        assert!(summarize(&h, "t")?.contains("与重算数量不同"));
        h["t"]["prompt"][2]["1"]["inputs"]["seed"] = json!(["5", 0]);
        assert!(summarize(&h, "t")?.contains("种子为外接输入"));
        h["t"]["prompt"][2]["1"]["inputs"] =
            json!({"random_mode":true,"random_count":1,"seed":42,"selection_data":"{}"});
        h["t"]["prompt"][2]["3"] = json!({"class_type":SHOW,"inputs":{"text":["1",1]}});
        h["t"]["prompt"][3]["extra_pnginfo"]["workflow"]["nodes"][2] = json!({"id":3,"type":SHOW,"widgets_values":[["B"]],"widgets_values_named":{"text_0":"secret"}});
        let s = summarize(&h, "t")?;
        assert!(
            s.contains("未保存候选")
                && s.contains("入队位置值相同 · 具名值不同")
                && !s.contains("secret")
        );
        h["t"]["prompt"][2]["3"]["inputs"]["text"] = json!(["6", 1]);
        let s = summarize(&h, "t")?;
        assert!(s.contains("缺少可核对") && !s.contains("位置值"));
        Ok(())
    }
}
