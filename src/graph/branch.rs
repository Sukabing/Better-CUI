//! ComfyUI 的 BranchNode 将分支选择器和连接名称表分成两个控件。
//! 后者没有插槽，执行时按输入顺序派生，不能用选择器的值反推当前分支。
use super::*;
use std::sync::LazyLock;

pub(crate) const CLASS: &str = "BranchNode";
const MATCH: &str = "COMFY_MATCHTYPE_V3";
const PREFIX: &str = "autogrow.branch";

/// 离线只对端口和控件布局已经核对的原版分支启用增长行为。
pub(crate) static META: LazyLock<V> = LazyLock::new(|| {
    json!({
        "name": CLASS, "python_module":"comfy_extras.nodes_logic",
        "input":{"required":{
            "autogrow":[crate::autogrow::TYPE,{"template":{"input":{"required":{},"optional":{
                "branch":[MATCH,{"lazy":true,"template":{"template_id":"switch","allowed_types":"*"}}]
            }},"prefix":"branch","min":1,"max":32}}],
            "branch":["STRING",{"widgetType":"COMFY_BRANCH_SELECTOR","multiline":false}],
            "branch_names":["ARRAY",{"widgetType":"COMFY_BRANCH_INPUT_NAMES","socketless":true}]
        }},
        "output":[MATCH],"output_name":["output"],"output_matchtypes":["switch"]
    })
});

/// 同名第三方节点可能提供额外控件，未核对的模板继续交由通用创建器处理。
pub(crate) fn schema(m: &V) -> bool {
    let fields = &m["input"]["required"];
    let group = &fields["autogrow"][1]["template"];
    let port = &group["input"]["optional"]["branch"];
    m["python_module"]
        .as_str()
        .is_none_or(|module| module == "comfy_extras.nodes_logic")
        && crate::prompt::fields(m).count() == 3
        && fields["autogrow"][0] == crate::autogrow::TYPE
        && group["prefix"] == "branch"
        && group["min"] == 1
        && group["max"] == 32
        && crate::prompt::fields(group).count() == 1
        && port[0] == MATCH
        && port[1]["template"]["template_id"] == "switch"
        && port[1]["template"]["allowed_types"] == "*"
        && fields["branch"][0] == "STRING"
        && fields["branch"][1]["widgetType"] == "COMFY_BRANCH_SELECTOR"
        && fields["branch_names"][0] == "ARRAY"
        && fields["branch_names"][1]["widgetType"] == "COMFY_BRANCH_INPUT_NAMES"
        && fields["branch_names"][1]["socketless"] == true
        && list(&m["output"]).len() == 1
        && m["output"][0] == MATCH
        && m["output_matchtypes"][0] == "switch"
}

pub(crate) fn initialize(n: &mut V, m: &V) {
    if n["type"] != CLASS || !schema(m) {
        return;
    }
    let Some(ports) = n["inputs"].as_array_mut() else {
        return;
    };
    ports.retain(|p| p["name"] != "branch_names");
    n["widgets_values"] = json!(["", []]);
    n["widgets_values_named"] = json!({"branch":"","branch_names":[]});
    n["outputs"][0]["type"] = json!("*");
    n["outputs"][0]["localized_name"] = json!("output");
    n["size"] = json!([270, 78]);
    refresh(n);
}

/// 校验工作流形状。只有最后的选择器可以接 STRING 线，不能参与类型匹配。
pub(crate) fn active(n: &V) -> bool {
    if n["type"] != CLASS
        || list(&n["outputs"]).len() != 1
        || list(&n["widgets_values"]).len() != 2
        || !n["widgets_values"][1].is_array()
    {
        return false;
    }
    let Some((selector, ports)) = list(&n["inputs"]).split_last() else {
        return false;
    };
    selector["name"] == "branch"
        && selector["type"] == "STRING"
        && (2..=32).contains(&ports.len())
        && ports.iter().enumerate().all(|(i, p)| {
            text(&p["name"])
                .strip_prefix(PREFIX)
                .and_then(|suffix| suffix.parse::<usize>().ok())
                == Some(i)
        })
}

/// 原版下拉框只收集已连接的分支。显示标签优先，并保留用户输入的空字符串。
pub(crate) fn choices(n: &V) -> Vec<String> {
    list(&n["inputs"])
        .iter()
        .filter(|p| text(&p["name"]).starts_with(PREFIX) && !p["link"].is_null())
        .map(|p| {
            p["label"]
                .as_str()
                .or_else(|| p["localized_name"].as_str())
                .unwrap_or_else(|| text(&p["name"]))
                .to_owned()
        })
        .collect()
}

pub(crate) fn sync(n: &mut V) {
    if !active(n) {
        return;
    }
    let names = json!(choices(n));
    n["widgets_values"][1] = names.clone();
    if n["widgets_values_named"].is_object() {
        n["widgets_values_named"]["branch_names"] = names;
    }
}

/// 在通用可增长输入完成槽位调整后恢复原版短名和类型。保留端口的自定义 label。
pub(crate) fn refresh(n: &mut V) {
    if !active(n) {
        return;
    }
    let ty = n["outputs"][0]["type"].clone();
    let ports = n["inputs"].as_array_mut().unwrap();
    let len = ports.len() - 1;
    ports[len]["localized_name"] = json!("branch");
    let connected = ports[..len].iter().filter(|p| !p["link"].is_null()).count();
    for (i, p) in ports[..len].iter_mut().enumerate() {
        p["localized_name"] = json!(format!("branch{i}"));
        p["shape"] = json!(7);
        p["type"] = if connected == 1 && !p["link"].is_null() {
            json!("*")
        } else {
            ty.clone()
        };
    }
    if let Some(size) = n["size"].as_array_mut()
        && size.len() == 2
    {
        let height = 38 + 20 * len;
        if size[1].as_f64().unwrap_or_default() < height as f64 {
            size[1] = json!(height);
        }
    }
    sync(n);
}

/// 还原 API 时，分支名只能从隐藏控件找回。以端口顺序配对，忽略 JSON 键的排列。
pub(crate) fn restore(n: &mut V, input: &V) -> Result<()> {
    if !active(n) {
        return Ok(());
    }
    let mut names = list(&n["widgets_values"][1]).to_vec().into_iter();
    refresh(n);
    for p in n["inputs"].as_array_mut().unwrap() {
        let name = text(&p["name"]);
        if !name.starts_with(PREFIX) || !input[name].is_array() {
            continue;
        }
        if let Some(label) = names.next() {
            ensure!(label.is_string(), "分支名称应为字符串");
            if label != p["localized_name"] {
                p["label"] = label;
            }
        }
    }
    ensure!(names.next().is_none(), "分支名称多于已连接的输入");
    Ok(())
}

pub(crate) fn check(n: &V, i: usize, ty: &V) -> Result<()> {
    if active(n) && text(&n["inputs"][i]["name"]).starts_with(PREFIX) {
        let output = &n["outputs"][0];
        ensure!(
            list(&output["links"]).is_empty() || compatible(text(&output["type"]), text(ty)),
            "分支输入与现有下游类型不兼容"
        );
    }
    Ok(())
}

pub(super) fn update(n: &mut V, i: usize, ty: Option<&V>) {
    if !active(n) || !text(&n["inputs"][i]["name"]).starts_with(PREFIX) {
        return;
    }
    let occupied = list(&n["inputs"])
        .iter()
        .any(|p| text(&p["name"]).starts_with(PREFIX) && !p["link"].is_null());
    if let Some(ty) = ty.filter(|t| *t != "*") {
        n["outputs"][0]["type"] = ty.clone();
    } else if !occupied && list(&n["outputs"][0]["links"]).is_empty() {
        n["outputs"][0]["type"] = json!("*");
    }
    refresh(n);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api_import, autogrow, prompt};

    fn catalog() -> V {
        json!({(CLASS): &*META,"Source":{"input":{"required":{}},"output":["IMAGE"]}})
    }

    #[test]
    fn branch_create_grow_and_drop() -> Result<()> {
        let m = catalog();
        let mut g = json!({"nodes":[],"links":[]});
        for class in ["Source", "Source", CLASS] {
            insert(&mut g, prompt::create(class, &m[class], [0., 0.]))?;
        }
        assert_eq!(g["nodes"][2]["widgets_values"], json!(["", []]));
        assert_eq!(list(&g["nodes"][2]["inputs"]).len(), 3);
        for i in 0..2 {
            let old = g.clone();
            connect(&mut g, (i, 0), (2, i))?;
            autogrow::after_links(&mut g, &old, &m);
            verify_links(&g)?;
            assert_eq!(
                g["nodes"][2]["inputs"][0]["type"],
                if i == 0 { "*" } else { "IMAGE" }
            );
            assert_eq!(g["nodes"][2]["inputs"][i + 1]["type"], "IMAGE");
        }
        let n = &mut g["nodes"][2];
        n["widgets_values"][0] = json!("branch1");
        prompt::sync_named(n, &META);
        assert_eq!(n["size"], json!([270, 98]));
        assert_eq!(n["widgets_values"][1], json!(["branch0", "branch1"]));
        let before = g.clone();
        disconnect(&mut g, &json!(1));
        autogrow::after_links(&mut g, &before, &m);
        verify_links(&g)?;
        let n = &g["nodes"][2];
        assert_eq!(n["size"], json!([270, 78]));
        assert_eq!(n["widgets_values"], json!(["branch1", ["branch0"]]));
        assert_eq!(n["inputs"][0]["type"], "*");
        assert_eq!(n["inputs"][0]["link"], 2);
        assert_eq!(n["outputs"][0]["type"], "IMAGE");
        let before = g.clone();
        disconnect(&mut g, &json!(2));
        autogrow::after_links(&mut g, &before, &m);
        assert_eq!(g["nodes"][2]["outputs"][0]["type"], "*");
        assert_eq!(
            g["nodes"][2]["widgets_values_named"],
            json!({"branch":"branch1","branch_names":[]})
        );
        verify_links(&g)
    }

    #[test]
    fn branch_named_api_roundtrip() -> Result<()> {
        let m = catalog();
        let api = json!({"1":{"class_type":"Source","inputs":{}},"2":{"class_type":"Source","inputs":{}},
          "3":{"class_type":CLASS,"inputs":{"branch":"背景","branch_names":{"__value__":["前景","背景"]},
              "autogrow.branch1":["2",0],"autogrow.branch0":["1",0]}}});
        let mut g = api_import::restore(&api, &m)?;
        verify_links(&g)?;
        assert_eq!(choices(&g["nodes"][2]), ["前景", "背景"]);
        assert_eq!(
            prompt::export_graph(&g, &m)?["3"]["inputs"],
            api["3"]["inputs"]
        );
        g["nodes"][2]["inputs"][0]["label"] = json!("重命名");
        assert_eq!(
            prompt::export_graph(&g, &m)?["3"]["inputs"]["branch_names"],
            json!({"__value__":["重命名","背景"]})
        );
        Ok(())
    }

    #[test]
    fn branch_plugin_does_not_specialize() {
        let mut m = META.clone();
        m["python_module"] = json!("custom_nodes.other");
        let n = prompt::create(CLASS, &m, [0., 0.]);
        assert!(!active(&n));
        assert_eq!(n["outputs"][0]["type"], MATCH);
        assert!(
            list(&n["inputs"])
                .iter()
                .any(|p| p["name"] == "branch_names")
        );
    }
}
