//! 对应原版 Comfy.SlotDefaults 的首选项判断。注册表按对端类型分组，
//! 每个非空分组首项为 Reroute。只在中键点中时查询当前目录，避免刷新
//! object_info 后沿用上一个服务的建议，也不在每帧为节点搜索建索引。
use crate::graph::{list, text};
use serde_json::Value as V;

const MATCH: &str = "COMFY_MATCHTYPE_V3";

/// 注册时拆开逗号声明，查找时却按当前槽的完整类型键匹配。通配符同样
/// 需要自己的分组，不代表可以随便找一个有声明的类型代替。
pub(super) fn supported(catalog: &V, slot: &V, out: bool) -> bool {
    let kind = match &slot["type"] {
        V::Array(items) if items.len() == 1 => text(&items[0]),
        v if v == -1 || v == "-1" => "_event_",
        v => text(v),
    };
    if kind.is_empty() || kind.contains(',') {
        return false;
    }
    catalog.as_object().is_some_and(|nodes| {
        nodes.values().any(|node| {
            if out {
                // 点输出时要有节点能消费该类型。搜索器也展示可选输入，
                // 中键菜单只注册必填输入，不能共用搜索器的宽松过滤条件。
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
        })
    })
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
}
