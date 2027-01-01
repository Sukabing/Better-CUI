//! 同一节点的多个多行输入共用剩余高度，端口、正文和点击区域共享世界坐标。
//! 与文件控件键序一一对应，字号或相机变化不会影响执行图或撤销记录。
use crate::{extensions, graph::*, prompt};
use serde_json::Value as V;

pub const EXPAND: &str = "PromptExpand";
pub const CAPTION: &str = "ImageCaptionNode";
pub const TAGGER: &str = "PixAITagger";

pub const JSON_PAGE: &str = "MossJSONPage";

pub(crate) const PAGE_FIELDS: [(&str, &str); 3] = [
    ("json_text", "STRING"),
    ("layout_override", "STRING"),
    ("seed_override", "INT"),
];

/// 仅识别已见过的三控件格式。即使正文暂时无法解析也要保留编辑焦点。
/// PNG 中的精简画布省去了未连接的控件端口。用两版输出签名和具名键集合
/// 交叉核对，允许编辑时具名副本暂时保留旧值，绝不根据正文推断参数。
pub fn json_page(n: &V) -> bool {
    let values = list(&n["widgets_values"]);
    if n["type"] != JSON_PAGE
        || values.len() != PAGE_FIELDS.len()
        || !values[0].is_string()
        || !values[1].is_string()
        || !(values[2].is_i64() || values[2].is_u64())
    {
        return false;
    }
    let Some(ports) = n["inputs"].as_array() else {
        return false;
    };
    if !ports.is_empty() {
        return ports.len() == PAGE_FIELDS.len()
            && ports.iter().zip(PAGE_FIELDS).all(|(p, (name, kind))| {
                p["name"] == name && p["widget"]["name"] == name && p["type"] == kind
            });
    }
    let outputs = list(&n["outputs"]);
    let expected = [
        ("PROMPT", "STRING"),
        ("WIDTH", "INT"),
        ("HEIGHT", "INT"),
        ("SEED", "INT"),
        ("STEPS", "INT"),
        ("CFG", "FLOAT"),
        ("REPORT", "STRING"),
        ("NEGATIVE", "STRING"),
    ];
    matches!(outputs.len(), 7 | 8)
        && outputs
            .iter()
            .zip(expected)
            .all(|(p, (k, t))| p["name"] == k && p["type"] == t)
        && n["widgets_values_named"].as_object().is_some_and(|o| {
            o.len() == PAGE_FIELDS.len() && PAGE_FIELDS.iter().all(|(k, _)| o.contains_key(*k))
        })
}

/// 这些文本有独立语法，不能让提示词权重快捷键插入括号或冒号。
pub fn structured(key: &str) -> bool {
    matches!(
        key,
        "json_text" | "timeline" | "manifest_json" | "regex_pattern" | "expression"
    )
}

/// 编辑过程中允许不完整的 JSON。只给出位置提示，避免错误信息泄露正文，
/// 不格式化、不替换、不阻止保存。限制实时检查的输入长度以免大文件卡住界面。
fn json_hint(body: &str) -> Option<String> {
    if body.len() > 256 * 1024 {
        return Some("JSON 超过 256 KiB · 未检查".into());
    }
    serde_json::from_str::<V>(body)
        .err()
        .map(|e| format!("JSON 解析失败 · 第 {} 行", e.line()))
}

pub struct Row {
    /// 随表单布局失效。相机缩放、平移和光标闪烁不触发重复解析。
    pub hint: Option<String>,
    pub y: f32,
    pub height: f32,
}
pub struct Layout {
    pub rows: Vec<Row>,
    pub height: f32,
}

impl Layout {
    /// 只处理由元数据明确声明的普通表单。加载器、专用面板和输出预览
    /// 有独立的空间分配规则。缺少字段或未知插件布局不猜测下标。
    pub fn read(n: &V, m: &V, height: f32) -> Option<Self> {
        let class = text(&n["type"]);
        let wl = crate::impact::weilin(n);
        if m.is_null()
            || (m["output_node"] == true && !wl)
            || crate::dynamic::enabled(m)
            || matches!(
                class,
                extensions::PROMPTS
                    | extensions::LOADER
                    | extensions::STACKER
                    | extensions::TRIGGER
                    | crate::moss::CLASS
                    | "TextToList"
                    | "Note"
                    | "MarkdownNote"
                    | "CLIPTextEncode"
                    | "PrimitiveStringMultiline"
            )
            || crate::director::known(n)
            || crate::kj::multi(class)
            || class.starts_with("VHS_")
            || !prompt::fields(m)
                .any(|(_, s)| s[0] == "STRING" && s[1]["multiline"] == true && prompt::widget(s))
        {
            return None;
        }
        let fields = prompt::names(n, m);
        let values = &n["widgets_values"];
        if fields.is_empty()
            || !(values.is_object()
                || list(values).len() == fields.len()
                || wl && fields.len() == 4)
        {
            return None;
        }
        let mut blocks = Vec::with_capacity(fields.len());
        for (i, k) in fields.iter().enumerate() {
            let spec = prompt::spec(m, k);
            if spec[1]["hidden"] == true || extensions::hidden(k) {
                return None;
            }
            let v = if values.is_object() {
                &values[k]
            } else {
                &values[i]
            };
            let multi = (!wl || k == "positive")
                && spec[0] == "STRING"
                && spec[1]["multiline"] == true
                && v.is_string();
            let hint = if multi && k == "timeline" && crate::loop_video::invalid(n) {
                Some("旧版参数 · 在属性中核对帧率接线和稿件".to_owned())
            } else if multi
                && (class == JSON_PAGE && k == "json_text"
                // 清单也可由路径或上游提供，空白正文不构成语法错误。
                || class == crate::h3::MANIFEST && k == "manifest_json" && !text(v).trim().is_empty())
            {
                json_hint(text(v))
            } else {
                None
            };
            blocks.push((multi, hint, crate::impact::hidden(n, k)));
        }
        Self::arrange(n, height, blocks)
    }

    /// 提升的文本与模型选择、数值等共用实例空间。只采用能唯一追到实际
    /// 控件的多行声明，其他项按普通单行处理，不向实例或共享定义写入尺寸。
    pub fn instance(
        n: &V,
        fields: &[String],
        defs: &[V],
        catalog: &V,
        height: f32,
    ) -> Option<Self> {
        let values = &n["widgets_values"];
        if fields.len() < 2 || (!values.is_object() && list(values).len() != fields.len()) {
            return None;
        }
        let blocks = fields
            .iter()
            .enumerate()
            .map(|(j, k)| {
                let v = if values.is_object() {
                    &values[k]
                } else {
                    &values[j]
                };
                let multi = v.is_string()
                    && crate::subgraph::bindings::resolve(defs, n, k, catalog)
                        .is_some_and(|binding| binding.multiline());
                (multi, None, false)
            })
            .collect();
        Self::arrange(n, height, blocks)
    }

    fn arrange(n: &V, height: f32, blocks: Vec<(bool, Option<String>, bool)>) -> Option<Self> {
        let class = text(&n["type"]);
        let count = blocks.iter().filter(|(multi, _, _)| *multi).count();
        if count == 0 {
            return None;
        }
        let offset = list(&n["inputs"])
            .iter()
            .filter(|p| !p["widget"].is_object())
            .count()
            .max(list(&n["outputs"]).len());
        let head = 36. + 22. * offset as f32;
        // 即使关闭删除开关也要保留提示行，切换时防止下方各控件跳位。
        let footer = if class == crate::h3::MANIFEST {
            24.
        } else {
            0.
        };
        let fixed = head
            + footer
            + 22. * blocks.iter().filter(|(m, _, hidden)| !m && !hidden).count() as f32
            + 7.;
        // 控件标签与光标至少占两行，拉高节点时额外空间只分给文本框。
        let step = ((height - fixed) / count as f32).max(66.);
        let mut y = head;
        let rows = blocks
            .into_iter()
            .map(|(multi, hint, hidden)| {
                let h = if hidden {
                    0.
                } else if multi {
                    step
                } else {
                    22.
                };
                let row = Row {
                    hint,
                    y: y + 9.,
                    height: (h - 3.).max(0.),
                };
                y += h;
                row
            })
            .collect();
        Some(Self {
            rows,
            height: y + 7. + footer,
        })
    }
}

pub fn title(class: &str, k: &str) -> &'static str {
    match (class, k) {
        ("StringConcatenate", "string_a") => "文本 A",
        ("StringConcatenate", "string_b") => "文本 B",
        ("RegexReplace", "string") => "原文",
        ("RegexReplace", "regex_pattern") => "正则表达式",
        ("RegexReplace", "replace") => "替换为",
        ("ComfyMathExpression", "expression") => "数学表达式",
        ("TextEncodeQwenImageEditPlus" | "TextGenerate", "prompt") => "提示词",
        (EXPAND | CAPTION, "custom_rule_content") => "自定义规则",
        (EXPAND | CAPTION, "user_prompt") => "用户提示词",
        (crate::loop_video::REF, "prompt") => "参考提示词 · <Picture 1> / <Video 1> / <Audio 1>",
        (crate::mmaudio::SAMPLER, "prompt") => "音频提示词",
        (crate::mmaudio::SAMPLER, "negative_prompt") => "负面提示词",
        (crate::loop_video::TIMELINE, "timeline") => "音频时间线",
        (JSON_PAGE, "json_text") => "JSON 正文",
        (crate::h3::MANIFEST, "manifest_json") => "合并清单 · JSON",
        (crate::saved_widgets::INSTRUCT, "custom_prompt") => "自定义提示词",
        (crate::saved_widgets::INSTRUCT, "system_prompt") => "系统提示词",
        (crate::impact::WL, "positive") => "提示词",
        (crate::impact::DETAIL, "wildcard") => "通配词",
        (TAGGER, "exclude_tags") => "排除标签 · 逗号分隔",
        _ => "",
    }
}

/// 服务列表完全由当前后端提供。保留文件中缺失的条目，提醒用户核对，
/// 避免刷新目录时无提示地换用另一个服务或重写旧规则。
pub fn stale(class: &str, k: &str, spec: &V, v: &V) -> bool {
    matches!(class, EXPAND | CAPTION)
        && matches!(k, "rule" | "llm_service" | "vlm_service")
        && !prompt::options(spec).is_empty()
        && !prompt::options(spec).contains(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compat::Report, controls::editor_meta};
    use serde_json::json;

    #[test]
    fn json_page_schema_and_parse_limits() {
        let doc = parse(include_str!("../examples/json-page.json")).unwrap();
        let n = &doc["nodes"][0];
        let meta = editor_meta(n, &V::Null);
        assert!(Layout::read(n, meta, 570.).unwrap().rows[0].hint.is_none());
        assert!(Report::scan(&doc, &json!({})).required.contains(JSON_PAGE));
        assert!(prompt::compile(&doc, &json!({})).is_err());
        let mut changed = n.clone();
        changed["widgets_values"][0] = json!("{\n invalid]");
        let form = Layout::read(&changed, editor_meta(&changed, &V::Null), 570.).unwrap();
        assert_eq!(
            form.rows[0].hint.as_deref(),
            Some("JSON 解析失败 · 第 2 行")
        );
        assert!(
            json_hint(&"1".repeat(256 * 1024 + 1))
                .unwrap()
                .contains("未检查")
        );
        changed["inputs"].as_array_mut().unwrap().swap(0, 1);
        assert!(editor_meta(&changed, &V::Null).is_null());
        assert!(editor_meta(n, &json!({JSON_PAGE:{"online":true}}))["online"] == true);
    }
}
