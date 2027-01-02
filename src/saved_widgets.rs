//! 原始工作流中可交叉核对的离线控件。只保存端口名、类型和文本框布局，
//! 不声明后端输出、默认值、文件列表或取值范围，不能用来创建节点或编译执行图。
use crate::{
    graph::{list, text},
    prompt,
};
use serde_json::{Value as V, json};
use std::sync::LazyLock;

pub const MUX: &str = "MMAudioMuxToSource";
pub const INSTRUCT: &str = "llama_cpp_instruct_adv";

static FORMS: LazyLock<V> = LazyLock::new(|| {
    let mut forms: V =
        serde_json::from_str(include_str!("saved_widgets.json")).expect("离线控件布局");
    for fields in forms.as_object_mut().unwrap().values_mut() {
        *fields = json!({"input":{"required":fields.take()}});
    }
    forms
});

/// 位置数组属于保存文件，不能按另一版后端的 input_order 重新解释。
/// 仅使用完整匹配的保存协议。具名副本在编辑时可能仍是上一次的值。
pub(crate) fn saved_order(n: &V) -> Option<Vec<String>> {
    match text(&n["type"]) {
        crate::h3::MANIFEST | MUX => Some(
            prompt::fields(offline(n)?)
                .map(|(k, _)| k.clone())
                .collect(),
        ),
        crate::multiline::JSON_PAGE if crate::multiline::json_page(n) => Some(
            crate::multiline::PAGE_FIELDS
                .iter()
                .map(|(k, _)| (*k).to_owned())
                .collect(),
        ),
        _ => None,
    }
}

/// 字段名和类型相同时允许服务端重新排序。若接线口变成控件或反过来，
/// 不按新顺序猜测额外值的含义。尤其不能把文件名或校验开关用作删除指令。
pub(crate) fn conflict(n: &V, meta: &V) -> Option<&'static str> {
    const FORM: &str = "保存的控件与后端字段不匹配，请核对插件版本和输入类型";
    const ORDER: &str = "位置值与具名控件不一致，请核对原始工作流后再运行";
    if !meta.is_object() {
        return None;
    }
    let class = text(&n["type"]);
    if crate::vhs::load::is_loader(class) {
        return crate::vhs::load::values(n, meta).err();
    }
    let expected: Vec<_> = match class {
        crate::h3::MANIFEST | MUX => prompt::fields(&FORMS[class])
            .map(|(k, s)| (k.as_str(), text(&s[0])))
            .collect(),
        crate::multiline::JSON_PAGE => crate::multiline::PAGE_FIELDS.to_vec(),
        crate::loop_video::TIMELINE if crate::loop_video::timeline(n) => vec![
            ("fps", "FLOAT"),
            ("timeline", "STRING"),
            ("seed", "INT"),
            ("steps", "INT"),
            ("cfg", "FLOAT"),
        ],
        _ => return None,
    };
    if expected.iter().any(|&(name, kind)| {
        let spec = prompt::spec(meta, name);
        !prompt::widget(spec) || spec[0] != kind
    }) || prompt::fields(meta)
        .filter(|(_, s)| prompt::widget(s))
        .count()
        != expected.len()
    {
        return Some(FORM);
    }
    let keys = prompt::names(n, meta);
    let values = &n["widgets_values"];
    if class != crate::loop_video::TIMELINE && saved_order(n).is_none() {
        // 刚按其他顺序创建的完整新节点也可使用，但需要端口、键和值一一对应。
        if values.is_array() {
            let mut ports = list(&n["inputs"]).iter().filter(|p| !p["widget"].is_null());
            if keys.len() != list(values).len()
                || !keys.iter().all(|k| {
                    ports.next().is_some_and(|p| {
                        p["name"] == *k
                            && p["widget"]["name"] == *k
                            && p["type"] == prompt::spec(meta, k)[0]
                    })
                })
                || ports.next().is_some()
            {
                return Some(FORM);
            }
        } else if !values.is_object() || keys.len() != expected.len() {
            return Some(FORM);
        }
    }
    let named = &n["widgets_values_named"];
    for (i, k) in keys.iter().enumerate() {
        let v = if values.is_object() {
            &values[k]
        } else {
            &values[i]
        };
        if named.get(k).is_some_and(|other| other != v) {
            return Some(ORDER);
        }
        // 对于已核实的接线旧稿，fps 格仅存放离线文字。此处只判断表单协议，
        // 编译时仍要求有效的 FLOAT 边，绝不将这格文字作为帧率提交。
        if k == "control_after_generate" || (k == "fps" && crate::loop_video::wired_draft(n, meta))
        {
            continue;
        }
        let valid = match text(&prompt::spec(meta, k)[0]) {
            "BOOLEAN" => v.is_boolean(),
            "STRING" => v.is_string(),
            "FLOAT" => v.is_number(),
            "INT" => v.is_i64() || v.is_u64(),
            _ => false,
        };
        if !valid {
            return Some(FORM);
        }
    }
    None
}

/// 从未安装插件的执行记录恢复表单。先在副本中按已核对的字段重排，
/// 再复用离线识别器校验类型。存在未知控件或接线覆盖控件时保留原始占位。
pub(crate) fn api_form(n: &V) -> Option<V> {
    let wired = n["inputs"].as_array()?;
    let class = text(&n["type"]);
    let fields: Vec<_> = match class {
        crate::multiline::JSON_PAGE if wired.is_empty() => crate::multiline::PAGE_FIELDS.to_vec(),
        crate::h3::MANIFEST if wired.len() <= 1 && wired.iter().all(|p| p["name"] == "after") => {
            prompt::fields(&FORMS[class])
                .map(|(k, s)| (k.as_str(), text(&s[0])))
                .collect()
        }
        _ => return None,
    };
    let values = n["widgets_values_named"].as_object()?;
    if values.len() != fields.len() {
        return None;
    }
    let mut draft = n.clone();
    let mut ordered = vec![];
    let ports = draft["inputs"].as_array_mut()?;
    for (name, kind) in fields {
        ordered.push(values.get(name)?.clone());
        ports.push(json!({"name":name,"type":kind,"link":null,"widget":{"name":name}}));
    }
    draft["widgets_values"] = V::Array(ordered);
    (crate::multiline::json_page(&draft) || offline(&draft).is_some()).then_some(draft)
}

/// 具名对象允许被排序，甚至在编辑期间短暂保留旧值，因此只检查键集合。
/// 模式必须同时符合文件中的端口顺序、值类型和字段总数。缺一项就回到通用编辑器。
pub fn offline(n: &V) -> Option<&'static V> {
    let form = FORMS.get(text(&n["type"]))?;
    let values = n["widgets_values"].as_array()?;
    let named = &n["widgets_values_named"];
    if !named.is_null() && named.as_object()?.len() != values.len() {
        return None;
    }
    let inputs = list(&n["inputs"]);
    // 精简清单只留下 after 连线。删除源文件等开关必须按原始字段顺序识别，
    // 缺少任一具名键、额外端口或未知输出版本均不能套用此布局。
    let compact = n["type"] == crate::h3::MANIFEST
        && inputs.len() == 1
        && inputs[0]["name"] == "after"
        && inputs[0]["type"] == "*"
        && inputs[0]["widget"].is_null()
        && named.is_object()
        && list(&n["outputs"]).len() == 2
        && ["report", "output_path"]
            .iter()
            .enumerate()
            .all(|(i, k)| n["outputs"][i]["name"] == *k && n["outputs"][i]["type"] == "STRING");
    let mut ports = inputs.iter().filter(|p| !p["widget"].is_null());
    let mut slots = values.iter();
    for (key, spec) in prompt::fields(form) {
        let v = slots.next()?;
        if !compact {
            let p = ports.next()?;
            if p["name"] != *key || p["widget"]["name"] != *key || p["type"] != spec[0] {
                return None;
            }
        }
        if !named.is_null() && named.get(key).is_none() {
            return None;
        }
        let valid = match text(&spec[0]) {
            "STRING" => v.is_string(),
            "COMBO" => v.is_string() || v.is_number(),
            "INT" => v.is_i64() || v.is_u64(),
            "FLOAT" => v.is_number(),
            "BOOLEAN" => v.is_boolean(),
            _ => false,
        };
        if !valid {
            return None;
        }
        // 这版指令节点的生成策略紧随 seed，没有同名端口，不能吞掉后续字段。
        if key == "seed"
            && (!matches!(
                slots.next()?.as_str()?,
                "fixed" | "randomize" | "increment" | "decrement"
            ) || (!named.is_null() && named.get("control_after_generate").is_none()))
        {
            return None;
        }
    }
    (ports.next().is_none() && slots.next().is_none()).then_some(form)
}

#[cfg(test)]
#[test]
fn compact_manifest_field_order_and_wrong_version() {
    let mut n = json!({
        "type":crate::h3::MANIFEST,
        "inputs":[{"name":"after","type":"*","link":7}],
        "outputs":[{"name":"report","type":"STRING"},{"name":"output_path","type":"STRING"}],
        "widgets_values":["","{}","","clip.mp4",false,true,false,""],
        "widgets_values_named":{"verify":true,"delete_sources":false,"skip_signature_check":false,
            "filename":"clip.mp4","output_dir":"","segment_dir":"","manifest_json":"{}","manifest_path":""}
    });
    assert!(offline(&n).is_some());
    n["widgets_values"][5] = json!(false);
    prompt::sync_named(&mut n, &V::Null);
    assert_eq!(n["widgets_values_named"]["verify"], false);
    assert_eq!(n["widgets_values_named"]["delete_sources"], false);
    assert_eq!(n["widgets_values_named"]["filename"], "clip.mp4");
    let mut wrong = n.clone();
    wrong["outputs"][0]["type"] = json!("BOOLEAN");
    assert!(offline(&wrong).is_none());
    n["widgets_values"][5] = json!("false");
    assert!(offline(&n).is_none());
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compat::Report, graph::parse};
    use anyhow::Result;

    fn catalog(n: &V) -> V {
        let mut required = json!({});
        for p in list(&n["inputs"])
            .iter()
            .filter(|p| p["widget"].is_object())
        {
            required[text(&p["name"])] = json!([p["type"], {}]);
        }
        let order: Vec<_> = required
            .as_object()
            .unwrap()
            .keys()
            .rev()
            .cloned()
            .collect();
        json!({(text(&n["type"])):{"input":{"required":required},"input_order":{"required":order},"output_node":true}})
    }

    #[test]
    fn saved_schema_reordered_and_conflicting() -> Result<()> {
        for (sample, key) in [
            (
                include_str!("../examples/saved-controls.json"),
                "delete_sources",
            ),
            (include_str!("../examples/json-page.json"), "json_text"),
        ] {
            let mut n = parse(sample)?["nodes"][0].clone();
            if key == "delete_sources" {
                n["widgets_values"][4] = json!(false);
                n["widgets_values"][5] = json!(true);
                prompt::sync_named(&mut n, &V::Null);
            }
            let cat = catalog(&n);
            let class = text(&n["type"]).to_owned();
            let id = crate::graph::key(&n["id"]);
            let targets = std::slice::from_ref(&id);
            let expected = n["widgets_values_named"].clone();
            for compressed in [false, true] {
                let mut doc = json!({"nodes":[n],"links":[]});
                if compressed {
                    doc["nodes"][0]["inputs"]
                        .as_array_mut()
                        .unwrap()
                        .retain(|p| p["widget"].is_null());
                    if class == crate::h3::MANIFEST {
                        // 示例是无输出的编辑样本。精简后只有两个已知输出可证明布局。
                        assert!(prompt::compile(&doc, &cat).is_err());
                        doc["nodes"][0]["outputs"] = json!([
                            {"name":"report","type":"STRING"},
                            {"name":"output_path","type":"STRING"}
                        ]);
                    }
                }
                assert_eq!(prompt::compile(&doc, &cat)?[&id]["inputs"], expected);
                assert_eq!(
                    prompt::compile_outputs(&doc, &cat, targets)?[&id]["inputs"],
                    expected
                );
                assert_eq!(Report::scan(&doc, &cat).incompatible, 0);
                let mut bad = cat.clone();
                bad[&class]["input"]["required"][key][0] = json!("INT");
                assert!(prompt::export_graph(&doc, &bad).is_err());
                assert!(prompt::compile_outputs(&doc, &bad, targets).is_err());
                assert_eq!(Report::scan(&doc, &bad).incompatible, 1);
                doc["nodes"][0]["widgets_values_named"][key] = json!(true);
                assert!(prompt::compile(&doc, &cat).is_err());
                assert_eq!(Report::scan(&doc, &cat).incompatible, 1);
                doc["nodes"][0]["mode"] = json!(2);
                assert_eq!(Report::scan(&doc, &cat).incompatible, 0);
            }
        }
        Ok(())
    }

    #[test]
    fn saved_schema_mux_inserted_boolean_is_not_a_filename() -> Result<()> {
        let ports: Vec<_> = prompt::fields(&FORMS[MUX])
            .map(|(k, s)| json!({"name":k,"widget":{"name":k},"type":s[0]}))
            .collect();
        let n =
            json!({"type":MUX,"id":1,"inputs":ports,"widgets_values":["in.mov","out.mp4","192k"]});
        let mut cat = catalog(&n);
        let doc = json!({"nodes":[n],"links":[]});
        assert_eq!(
            prompt::compile(&doc, &cat)?["1"]["inputs"]["source_video"],
            "in.mov"
        );
        cat[MUX]["input"]["required"]["keep_original_audio"] = json!(["BOOLEAN",{"default":true}]);
        assert!(prompt::export_graph(&doc, &cat).is_err());
        assert_eq!(Report::scan(&doc, &cat).incompatible, 1);
        Ok(())
    }
}
