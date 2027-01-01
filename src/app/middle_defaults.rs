//! Comfy.SlotDefaults 按对端类型注册节点。中键选首项，松线菜单取前 N 项。
//! 仅在实际点击或松线时读取当前目录，避免缓存上个服务的建议或逐帧重建索引。
use crate::graph::{list, text};
use serde_json::Value as V;

const MATCH: &str = "COMFY_MATCHTYPE_V3";

/// 注册时拆开逗号声明，查找时却按当前槽的完整类型键匹配。通配符同样
/// 需要自己的分组，不代表可以随便找一个有声明的类型代替。
fn slot_key(slot: &V) -> Option<&str> {
    let kind = match &slot["type"] {
        V::Array(items) if items.len() == 1 => text(&items[0]),
        v if v == -1 || v == "-1" => "_event_",
        v => text(v),
    };
    (!kind.is_empty() && !kind.contains(',')).then_some(kind)
}

fn matches(node: &V, kind: &str, out: bool) -> bool {
    if out {
        // 点输出时要有节点能消费该类型。搜索器也展示可选输入，
        // 松线菜单只注册必填输入，不能共用搜索器的宽松过滤条件。
        inputs(&node["input"], kind, None, true)
    } else {
        list(&node["output"]).iter().enumerate().any(|(i, ty)| {
            if ty == MATCH {
                let id = text(&node["output_matchtypes"][i]);
                !id.is_empty() && inputs(&node["input"], kind, Some(id), true)
            } else {
                declared(ty, kind)
            }
        })
    }
}

/// 中键只需判断表中是否存在该类型，避免为首项分配和排序整个目录。
pub(super) fn supported(catalog: &V, slot: &V, out: bool) -> bool {
    let Some(kind) = slot_key(slot) else {
        return false;
    };
    catalog
        .as_object()
        .is_some_and(|nodes| nodes.values().any(|n| matches(n, kind, out)))
}

/// 返回类名而非显示名。原版按 Object.keys 的注册顺序取候选，和搜索热度无关。
/// Reroute 仅在至少有一个匹配项时出现，并占用用户设置的一个名额。
pub(super) fn suggestions(catalog: &V, slot: &V, out: bool, count: usize) -> Vec<String> {
    let mut result = Vec::new();
    let (Some(nodes), Some(kind)) = (catalog.as_object(), slot_key(slot)) else {
        return result;
    };
    if count == 0 {
        return result;
    }
    // serde_json 的 preserve_order 保留接口顺序。纯整数键是例外，浏览器把它们
    // 按数组下标升序放在开头。"03" 和 2^32-1 仍是普通字符串，维持插入顺序。
    let mut ordered: Vec<_> = nodes.iter().collect();
    ordered.sort_by_key(|(id, _)| {
        id.parse::<u32>()
            .ok()
            .filter(|v| v.to_string() == **id)
            .unwrap_or(u32::MAX)
    });
    for (key, node) in ordered {
        if !matches(node, kind, out) {
            continue;
        }
        if result.is_empty() {
            result.push(crate::graph::legacy::CLASS.to_owned());
        }
        // 部分离线目录只用键保存类名。插件别名或多端口匹配都只能占一个位置。
        let name = node["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(key);
        if result.len() < count && !result.iter().any(|id| id == name) {
            result.push(name.to_owned());
        }
        if result.len() == count {
            break;
        }
    }
    result
}

/// 旧版组合框可能把模型文件名列表直接写在类型位置。不要把文件名当成端口类型。
fn declared(ty: &V, kind: &str) -> bool {
    if ty.is_array() {
        kind == "COMBO"
    } else {
        text(ty).split(',').any(|part| part.trim() == kind)
    }
}

/// template 指定时沿同名 MatchType 模板求输出类型，含可选参数和所有动态分支。
/// 普通输入只跳过可选根的整棵子树。嵌套的可选容器仍可能包含必填子槽。
fn inputs(schema: &V, kind: &str, template: Option<&str>, root: bool) -> bool {
    ["required", "optional"].into_iter().any(|group| {
        let optional = group == "optional";
        if root && optional && template.is_none() {
            return false;
        }
        let Some(fields) = schema[group].as_object() else {
            return false;
        };
        fields.iter().any(|(name, spec)| {
            // V1 转换到 V2 后同名可选项会覆盖必填项。
            if root && !optional && schema["optional"].get(name).is_some() {
                return false;
            }
            let opts = &spec[1];
            let nested = |child: &V| inputs(child, kind, template, false);
            match text(&spec[0]) {
                crate::dynamic::TYPE => list(&opts["options"])
                    .iter()
                    .any(|option| option["key"].is_string() && nested(&option["inputs"])),
                crate::autogrow::TYPE => nested(&opts["template"]["input"]),
                "COMFY_DYNAMICGROUP_V3" => nested(&opts["template"]),
                ty => {
                    let registered = !optional && (opts["forceInput"] == true || !widget(kind));
                    if ty == MATCH {
                        let t = &opts["template"];
                        t["template_id"].as_str().is_some_and(|id| {
                            template.map_or(registered, |requested| requested == id)
                                && t["allowed_types"].is_string()
                                && declared(&t["allowed_types"], kind)
                        })
                    } else {
                        template.is_none() && registered && declared(&spec[0], kind)
                    }
                }
            }
        })
    })
}

/// 原版 1.58.5 内建控件。额外前端扩展定义的控件不在后端目录中。
fn widget(kind: &str) -> bool {
    matches!(
        kind,
        "INT"
            | "FLOAT"
            | "BOOLEAN"
            | "STRING"
            | "MARKDOWN"
            | "COMBO"
            | "IMAGEUPLOAD"
            | "COLOR"
            | "IMAGECOMPARE"
            | "BOUNDING_BOX"
            | "CHART"
            | "GALLERIA"
            | "PAINTER"
            | "COMPOSITOR"
            | "TEXTAREA"
            | "CURVE"
            | "RANGE"
            | "VIDEO_EDIT"
            | "RESOLUTION_PREVIEW"
            | "BOUNDING_BOXES"
            | "LIGHT_INFO_PREVIEW"
            | "COLORS"
            | crate::dynamic::TYPE
            | "COMFY_DYNAMICGROUP_V3"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn direction_and_exact_slot_key() {
        let catalog = json!({"Node":{
            "input":{"required":{"a":["IMAGE, MASK"]},"optional":{"b":["AUDIO"]}},
            "output":["VIDEO, MASK","*",["red","green"]]
        }});
        let accepts = |ty: &str, out| supported(&catalog, &json!({"type":ty}), out);
        assert!(accepts("IMAGE", true) && !accepts("IMAGE", false));
        assert!(!accepts("VIDEO", true) && accepts("VIDEO", false));
        assert!(accepts("MASK", true) && accepts("MASK", false));
        assert!(accepts("*", false) && !accepts("*", true));
        assert!(accepts("COMBO", false) && !accepts("red", false));
        for kind in ["", "image", "AUDIO", "IMAGE,MASK", "UNKNOWN"] {
            assert!(!accepts(kind, true) && !accepts(kind, false));
        }
        assert!(!supported(
            &catalog,
            &json!({"type":["IMAGE","MASK"]}),
            true
        ));
        assert!(!supported(&V::Null, &json!({"type":"*"}), true));
    }

    #[test]
    fn widget_suggestions_require_a_socket() {
        let catalog = json!({"Node":{"input":{"required":{
            "seed":["INT"],"text":["STRING",{"forceInput":true}],
            "choices":[["cat","dog"]],"any":["*"]
        }},"output":["INT"]}});
        let seed = json!({"type":"INT","widget":{"name":"seed"}});
        assert!(supported(&catalog, &seed, false));
        assert!(!supported(&catalog, &seed, true));
        assert!(supported(&catalog, &json!({"type":"STRING"}), true));
        assert!(!supported(&catalog, &json!({"type":"COMBO"}), true));
    }

    #[test]
    fn dynamic_branches_and_matching_output_template() {
        let choice = json!([crate::dynamic::TYPE, {"options":[
            {"key":"first","inputs":{"required":{"first":["A"]}}},
            {"key":"second","inputs":{"required":{"g":[crate::autogrow::TYPE,
                {"template":{"input":{"required":{"other":["B"]}}}}]}}}
        ]}]);
        let matching = |id: &str, kinds: &str| {
            json!([MATCH,{"template":{
                "template_id":id, "allowed_types":kinds
            }}])
        };
        let catalog = json!({"Node":{
            "input":{
                "required":{"choice":choice, "a":matching("x", "C,D")},
                "optional":{"b":matching("x","E"),"c":matching("y","F")}
            },
            "output":[MATCH],"output_matchtypes":["x"]
        }});
        for kind in ["A", "B", "C", "D", "E", "F", MATCH, crate::dynamic::TYPE] {
            let slot = json!({"type":kind});
            assert_eq!(
                supported(&catalog, &slot, true),
                matches!(kind, "A" | "B" | "C" | "D")
            );
            assert_eq!(
                supported(&catalog, &slot, false),
                matches!(kind, "C" | "D" | "E")
            );
        }
    }

    #[test]
    fn suggestion_order_and_limit_match_registration() {
        let both = |name: &str| {
            json!({
                "name":name, "display_name":"相同标题",
                "input":{"required":{"a":["IMAGE"],"b":["IMAGE, MASK"]}},
                "output":["IMAGE","IMAGE"]
            })
        };
        let catalog = json!({
            "Z":both("Z"),"duplicate":both("Z"),
            "03":both("03"),"8":both("8"),"2":both("2"),
            "A":both("A"),"Reroute":both("Reroute"),
            "alias":both("A"),"offline":{"input":{"required":{"i":["IMAGE"]}},"output":["IMAGE"]}
        });
        let slot = json!({"type":"IMAGE"});
        let order = ["Reroute", "2", "8", "Z", "03", "A", "offline"];
        for out in [true, false] {
            for cap in [0, 1, 5, 100] {
                assert_eq!(
                    suggestions(&catalog, &slot, out, cap),
                    order[..cap.min(order.len())]
                );
            }
            for key in ["NOT_AVAILABLE", "IMAGE,MASK", "image"] {
                assert!(suggestions(&catalog, &json!({"type":key}), out, 5).is_empty());
            }
        }
    }

    #[test]
    fn real_menu_heads_keep_class_names_in_both_directions() {
        let catalog = json!({
            "VAEEncode":{"input":{"required":{"pixels":["IMAGE"]}}},
            "VAEEncodeForInpaint":{"input":{"required":{"pixels":["IMAGE"],"mask":["MASK"]}}},
            "SaveImage":{"input":{"required":{"images":["IMAGE"]}}},
            "SkipOptional":{"input":{"optional":{"image":["IMAGE"]}}},
            "PreviewImage":{"input":{"required":{"images":["IMAGE"]}}},
            "ImageScale":{"input":{"required":{"image":["IMAGE"]}}},
            "GetImageSize":{"output":["INT","INT"]},
            "GetLatentSize":{"output":["INT"]},
            "TrainLoraNode":{"output":["LORA","INT"]},
            "GetAudioLatentSize":{"output":["INT"]}
        });
        assert_eq!(
            suggestions(&catalog, &json!({"type":"IMAGE"}), true, 5),
            [
                "Reroute",
                "VAEEncode",
                "VAEEncodeForInpaint",
                "SaveImage",
                "PreviewImage"
            ]
        );
        assert_eq!(
            suggestions(&catalog, &json!({"type":"INT"}), false, 5),
            [
                "Reroute",
                "GetImageSize",
                "GetLatentSize",
                "TrainLoraNode",
                "GetAudioLatentSize"
            ]
        );
    }

    /// 真实运行时表由隔离浏览器导出。直接比对每组完整类名序列，
    /// 不能只按长度、前五项或集合判定，否则同类节点换序不会暴露。
    #[test]
    #[ignore = "由 scripts/compat/slot_defaults_reference.py 提供原版注册表和目录"]
    fn browser_catalog_suggestions() -> anyhow::Result<()> {
        let path = std::env::var_os("BETTER_CUI_SLOT_DEFAULTS")
            .ok_or_else(|| anyhow::anyhow!("缺少原版注册表"))?;
        let data: V = serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(path)?))?;
        let catalog = &data["catalog"];
        assert!(catalog.as_object().is_some_and(|map| !map.is_empty()));
        for cap in [1usize, 5, 100] {
            let tables = &data["tables"][cap.to_string()];
            for (side, out) in [("out", true), ("in", false)] {
                let sets = tables[side].as_object().expect("缺少建议表");
                assert!(!sets.is_empty());
                for (kind, expected) in sets {
                    let slot = json!({"type":kind});
                    let names = suggestions(catalog, &slot, out, cap);
                    assert!(!names.is_empty());
                    assert_eq!(json!(names), *expected, "{side} {kind} cap={cap}");
                    assert!(supported(catalog, &slot, out));
                }
                println!(
                    "slot_defaults count={cap} side={side} groups={}",
                    sets.len()
                );
            }
        }
        Ok(())
    }
}
