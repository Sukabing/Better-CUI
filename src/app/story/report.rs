//! 历史分镜报告的只读检查。保留打开时的核对结果，不缓存正文，也不借此替用户
//! 在两份 ShowText 记录间作选择。版式复用仍须经过 single_display 的逐字校验。
use super::*;
use crate::extensions::display_item;

/// 预览与复用版式必须检查同一条直连边。多条报告、接错槽和断开的边均不采信。
pub(super) fn sink<'a>(doc: &'a V, node: &V) -> Option<&'a V> {
    let mut links = list(&doc["links"])
        .iter()
        .filter(|l| slot(l, 1) == &node["id"] && slot(l, 2) == 6);
    let link = links.next()?;
    if links.next().is_some() || slot(link, 4) != 0 {
        return None;
    }
    let dst = list(&doc["nodes"])
        .iter()
        .find(|n| &n["id"] == slot(link, 3))?;
    if dst["type"] != "ShowText|pysssss" || &dst["inputs"][0]["link"] != slot(link, 0) {
        return None;
    }
    Some(dst)
}

struct Summary {
    prompt: usize,
    negative: Option<usize>,
    differences: Vec<&'static str>,
    missing: bool,
}

impl Summary {
    /// 仅识别已核对的报告格式。按行解析计数，台词中恰好出现关键字时不能当成控制字段。
    fn compare(raw: &str, data: &V) -> Option<Self> {
        if raw.len() > MAX {
            return None;
        }
        let mut lines = raw.lines();
        let mut fields = lines.next()?.split('｜').map(str::trim);
        let (cast, panels) = fields
            .next()?
            .strip_prefix("JSON：")?
            .strip_suffix(" 格")?
            .split_once(" 人 / ")?;
        let style = fields.next()?.strip_prefix("画风=")?;
        fields.next()?.strip_prefix("版面=")?;
        let (width, height) = fields.next()?.split_once('×')?;
        if fields.next().is_some() {
            return None;
        }
        let mut numbers = lines.next()?.split_whitespace();
        let seed = numbers.next()?.strip_prefix("seed=")?.parse::<u64>().ok()?;
        let steps = numbers
            .next()?
            .strip_prefix("steps=")?
            .parse::<u64>()
            .ok()?;
        let cfg = numbers.next()?.strip_prefix("cfg=")?.parse::<f64>().ok()?;
        if numbers.next().is_some() || !cfg.is_finite() {
            return None;
        }
        // 较早的具名报告只记录正面字数。缺失与显式为零分开呈现。
        let lengths = lines
            .next_back()?
            .strip_prefix("prompt ")?
            .strip_suffix(" 字")?;
        let (positive, negative) = match lengths.split_once(" 字 ｜ negative ") {
            Some((p, n)) => (p, Some(n.parse().ok()?)),
            None => (lengths, None),
        };
        let prompt = positive.parse().ok()?;
        let mut boxes = 0;
        let mut empty = 0;
        for line in lines {
            boxes += usize::from(line.starts_with("⚠ 格") && line.ends_with(" 用自定义 boxes"));
            empty += usize::from(line.starts_with("  格") && line.contains(" [无人物]"));
        }
        let layout = &data["layout"];
        let scenes = list(&data["panels"]);
        let mut differences = Vec::new();
        let mut check = |ok: bool, label: &'static str| {
            if !ok {
                differences.push(label);
            }
        };
        check(
            list(&data["characters"]).len() == cast.parse::<usize>().ok()?,
            "角色数",
        );
        check(scenes.len() == panels.parse::<usize>().ok()?, "格数");
        check(layout["style"] == style, "画风");
        check(layout["seed"] == seed, "种子");
        check(layout["steps"] == steps, "步数");
        check(layout["cfg"].as_f64() == Some(cfg), "CFG");
        for (k, v, label) in [("width", width, "宽"), ("height", height, "高")] {
            let value = v.parse::<u64>().ok()?;
            check(layout.get(k).is_none_or(|n| n == value), label);
        }
        check(
            boxes == scenes.iter().filter(|p| p.get("boxes").is_some()).count(),
            "手工框格数",
        );
        check(
            empty == scenes.iter().filter(|p| p["actors"] == "none").count(),
            "无人物格数",
        );
        // 按 Unicode 字符数核对，避免用 UTF-8 字节数或猜测旧插件的缺省内容。
        if let (Some(value), Some(negative)) = (layout.get("negative"), negative) {
            check(
                value
                    .as_str()
                    .is_some_and(|s| s.chars().count() == negative),
                "负面词字数",
            );
        }
        Some(Self {
            prompt,
            negative,
            differences,
            missing: layout.get("negative").is_none() && negative.is_some_and(|n| n > 0),
        })
    }
}

pub(super) struct Review {
    canvas: Option<Summary>,
    named: Option<Summary>,
    conflict: bool,
    between: Vec<&'static str>,
}

/// 两份报告可以分别通过正文检查，但提示词长度、目录名或逐格描述仍不同。
/// 仅在两份已解析的报告之间比较。中间行按原顺序逐行核对，不保存文本副本。
fn compare_reports(left: (&str, &Summary), right: (&str, &Summary)) -> Vec<&'static str> {
    let ((a, first), (b, second)) = (left, right);
    let mut lines_a = a.lines();
    let mut lines_b = b.lines();
    let mut header_a = lines_a
        .next()
        .unwrap_or_default()
        .split('｜')
        .map(str::trim);
    let mut header_b = lines_b
        .next()
        .unwrap_or_default()
        .split('｜')
        .map(str::trim);
    let mut labels = Vec::new();
    for label in ["角色或格数", "画风", "版面名", "画幅"] {
        if header_a.next() != header_b.next() {
            labels.push(label);
        }
    }
    if lines_a.next() != lines_b.next() {
        labels.push("采样参数行");
    }
    lines_a.next_back();
    lines_b.next_back();
    if !lines_a.eq(lines_b) {
        labels.push("逐格记录");
    }
    if first.prompt != second.prompt {
        labels.push("提示词字数");
    }
    match (first.negative, second.negative) {
        (None, Some(_)) | (Some(_), None) => labels.push("一份未记负面词字数"),
        (Some(x), Some(y)) if x != y => labels.push("负面词字数"),
        _ => {}
    }
    labels
}

impl Review {
    pub(super) fn read(doc: &V, node: &V, data: &V) -> Option<Self> {
        let dst = sink(doc, node)?;
        let [value] = list(&dst["widgets_values"]) else {
            return None;
        };
        let raw = display_item(value)?;
        let named = if dst["widgets_values_named"].is_null() {
            None
        } else {
            let fields = dst["widgets_values_named"].as_object()?;
            if fields.len() != 1 {
                return None;
            }
            Some(display_item(fields.get("text_0")?)?)
        };
        let canvas = Summary::compare(raw, data);
        let other = named.filter(|s| *s != raw);
        let named = other.and_then(|s| Summary::compare(s, data));
        let between = match (&canvas, &named, other) {
            (Some(a), Some(b), Some(value)) => compare_reports((raw, a), (value, b)),
            _ => Vec::new(),
        };
        (canvas.is_some() || named.is_some()).then_some(Self {
            between,
            canvas,
            named,
            conflict: other.is_some(),
        })
    }

    /// 独立对照脚本和编辑器只比较汇总计数，禁止打印私人提示词和报告。
    #[cfg(test)]
    pub(super) fn counts(&self) -> [usize; 9] {
        [
            usize::from(
                self.canvas
                    .as_ref()
                    .is_some_and(|c| c.differences.is_empty()),
            ),
            usize::from(self.conflict),
            usize::from(
                self.named
                    .as_ref()
                    .is_some_and(|n| !n.differences.is_empty()),
            ),
            usize::from(
                self.named
                    .as_ref()
                    .is_some_and(|n| n.differences.is_empty()),
            ),
            usize::from(self.canvas.as_ref().is_some_and(|c| c.missing)),
            usize::from(self.between.contains(&"提示词字数")),
            usize::from(self.between.contains(&"逐格记录")),
            usize::from(self.between.contains(&"版面名")),
            usize::from(self.between.contains(&"画风")),
        ]
    }

    pub(super) fn show(&self, ui: &mut Ui) {
        ui.collapsing("历史报告核对（打开时）", |ui| {
            ui.weak("仅与打开时的分镜正文比较，不计算外接输入或覆盖值。字数相同也无法确认原文。");
            for (label, entry) in [("画布位置值", &self.canvas), ("具名值", &self.named)] {
                let Some(row) = entry else {
                    if self.conflict {
                        ui.label(format!("{label} · 报告格式未识别"));
                    }
                    continue;
                };
                let length = row
                    .negative
                    .map_or_else(|| "字数未记录".to_owned(), |n| format!("{n} 字"));
                ui.label(format!(
                    "{label} · 提示词 {} 字 · 负面词{length}",
                    row.prompt
                ));
                if row.differences.is_empty() {
                    ui.weak("可核对字段未发现差异");
                } else {
                    ui.colored_label(
                        C::LIGHT_YELLOW,
                        format!("与正文不同 · {}", row.differences.join("、")),
                    );
                }
                if row.missing {
                    ui.colored_label(
                        C::LIGHT_YELLOW,
                        "正文未填负面词。旧报告只有字数，不能还原原文。请核对采样器的负面接线。",
                    );
                }
            }
            if !self.between.is_empty() {
                ui.colored_label(
                    C::LIGHT_YELLOW,
                    format!("两份报告的差异 · {}", self.between.join("、")),
                );
            }
            if self.conflict {
                ui.strong("两份报告不同。请在 ShowText 节点核对后手动选择。");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "JSON：1 人 / 2 格 ｜ 画风=水彩 ｜ 版面=测试 ｜ 512×768\nseed=13 steps=8 cfg=1.5\n⚠ 格1 用自定义 boxes\n  格2 [无人物] 远景\nprompt 932 字 ｜ negative 2 字";

    fn data() -> V {
        json!({"layout":{"seed":13,"steps":8,"cfg":1.5,"style":"水彩","negative":"雨🦀"},
            "characters":[{"name":"A"}],"panels":[{"boxes":[[0,0,1,1]]},{"actors":"none"}]})
    }

    #[test]
    fn differing_reports_are_never_selected_automatically() {
        let mut doc = json!({"links":[[1,1,6,2,0,"STRING"]],"nodes":[{
            "id":2,"type":"ShowText|pysssss","inputs":[{"link":1}],
            "widgets_values":[[SAMPLE]],"widgets_values_named":{"text_0":SAMPLE.replace("seed=13","seed=12")}}]});
        let before = doc.clone();
        let node = json!({"id":1});
        let review = Review::read(&doc, &node, &data()).unwrap();
        assert!(review.conflict && review.canvas.unwrap().differences.is_empty());
        assert_eq!(review.named.unwrap().differences, ["种子"]);
        assert!(crate::extensions::single_display(&doc["nodes"][0]).is_none());
        assert_eq!(doc, before);
        doc["nodes"][0]["widgets_values"] = json!([[SAMPLE, SAMPLE]]);
        assert!(Review::read(&doc, &node, &data()).is_none());
    }

    #[test]
    fn report_pair_can_disagree_even_when_both_match_the_body() {
        let other = SAMPLE
            .replace("测试", "旧版")
            .replace("远景", "近景")
            .replace("932 字 ｜ negative 2", "551");
        let a = Summary::compare(SAMPLE, &data()).unwrap();
        let b = Summary::compare(&other, &data()).unwrap();
        assert!(a.differences.is_empty() && b.differences.is_empty());
        assert_eq!(
            compare_reports((SAMPLE, &a), (&other, &b)),
            ["版面名", "逐格记录", "提示词字数", "一份未记负面词字数"]
        );
        assert!(compare_reports((SAMPLE, &a), (&SAMPLE.replace('\n', "\r\n"), &a)).is_empty());
    }

    #[test]
    fn missing_and_empty_negative_are_distinct() {
        let mut data = data();
        data["layout"]
            .as_object_mut()
            .unwrap()
            .shift_remove("negative");
        let summary = Summary::compare(SAMPLE, &data).unwrap();
        assert!(summary.missing && summary.differences.is_empty());
        assert_eq!((summary.prompt, summary.negative), (932, Some(2)));
        let old = Summary::compare(SAMPLE.split_once(" ｜ negative").unwrap().0, &data).unwrap();
        assert!(old.negative.is_none() && !old.missing);
        data["layout"]["negative"] = json!("");
        let summary = Summary::compare(SAMPLE, &data).unwrap();
        assert!(!summary.missing);
        assert_eq!(summary.differences, ["负面词字数"]);
        assert!(Summary::compare(&SAMPLE.replace("prompt 932", "prompt ?"), &data).is_none());
    }
}
