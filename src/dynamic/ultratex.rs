//! UltraTex 额外参考图是可选数据端口，不是控件。视角顺序与上游
//! nodes_ultratex.py 的 VIEW_NAMES 一致，正面参考图由独立的 reference 输入提供。
use super::*;

pub(super) const CLASS: &str = "UltraTexConditioning";
const VIEWS: [&str; 5] = [
    "extra_views.right",
    "extra_views.back",
    "extra_views.left",
    "extra_views.top",
    "extra_views.bottom",
];

/// 只处理已核对的五向图像分支。目录可能按字段名排序，不能依靠字典顺序，
/// 也不能因同名旧版插件没有这五个输入就清理原图中留存的连接。
pub(super) fn schema(meta: &V) -> bool {
    let mode = prompt::spec(meta, "extra_views");
    let choices = prompt::options(mode);
    mode[0] == TYPE
        && choices.iter().any(|o| o["key"] == "off")
        && choices.iter().any(|o| {
            let inputs = &o["inputs"]["optional"];
            o["key"] == "on"
                && inputs.as_object().is_some_and(|m| m.len() == VIEWS.len())
                && VIEWS
                    .iter()
                    .all(|name| inputs[name.trim_start_matches("extra_views.")][0] == "IMAGE")
        })
}

pub(super) fn index(name: &str) -> Option<usize> {
    VIEWS.iter().position(|&key| name == key)
}

/// 复用已有端口里的标签和连线。关闭分支时由公共重建路径阻止误删普通线和悬空线。
pub(super) fn arrange_ports(ports: &mut Vec<V>, mapping: &mut [Option<usize>]) {
    for name in VIEWS {
        if !ports.iter().any(|p| p["name"] == name) {
            ports.push(json!({"name":name,"type":"IMAGE","link":null}));
        }
    }
    arrange(ports, mapping, |p| match text(&p["name"]) {
        "extra_views" => 1,
        name => index(name).map_or(0, |i| i + 2),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        api_import,
        graph::{connect, disconnect, verify_links},
    };

    #[test]
    fn ultratex_switch_and_api_roundtrip() -> Result<()> {
        // 故意以字母顺序提供视角，并将五个不同的图像输出接入，避免误换左右仍通过。
        let cat = json!({
            "Source":{"input":{"required":{}},"output":["CONDITIONING","VAE","IMAGE","MASK","IMAGE","IMAGE","IMAGE","IMAGE","IMAGE","IMAGE"]},
            "UltraTexConditioning":{"input_order":{"required":["conditioning","vae","normals","masks","reference","extra_views"],"optional":["reference_mask"]},
            "input":{"required":{"conditioning":["CONDITIONING"],"vae":["VAE"],"normals":["IMAGE"],"masks":["MASK"],"reference":["IMAGE"],
                "extra_views":[TYPE,{"options":[{"key":"off","inputs":{"required":{}}},
                {"key":"on","inputs":{"optional":{"back":["IMAGE"],"bottom":["IMAGE"],"left":["IMAGE"],"right":["IMAGE"],"top":["IMAGE"]}}}]}]},
                "optional":{"reference_mask":["MASK"]}},"output":["CONDITIONING"]},
            "Sink":{"input":{"required":{"value":["CONDITIONING"]}},"output_node":true,"output":[]}
        });
        let meta = &cat[CLASS];
        let mut api = json!({
            "1":{"class_type":"Source","inputs":{}},
            "2":{"class_type":CLASS,"inputs":{"conditioning":["1",0],"vae":["1",1],"normals":["1",2],"masks":["1",3],
              "reference":["1",4],"reference_mask":["1",3],"extra_views":"on"}},
            "3":{"class_type":"Sink","inputs":{"value":["2",0]}}
        });
        for (i, name) in VIEWS.iter().enumerate() {
            api["2"]["inputs"][*name] = json!(["1", 5 + i]);
        }
        let switch = |g: &V, mode: &str| {
            let mut n = g["nodes"][1].clone();
            let keys = prompt::names(&n, meta);
            n["widgets_values"][0] = json!(mode);
            changed(g, 1, n, meta, &keys)
        };
        let mut g = api_import::restore(&api, &cat)?;
        verify_links(&g)?;
        assert_eq!(
            prompt::compile(&g, &cat)?["2"]["inputs"],
            api["2"]["inputs"]
        );
        for (i, name) in VIEWS.iter().enumerate() {
            let p = &g["nodes"][1]["inputs"][7 + i];
            assert_eq!(p["name"], *name);
            assert!(p["widget"].is_null());
            assert!(switch(&g, "off").is_err());
            let link = p["link"].clone();
            disconnect(&mut g, &link);
        }
        let (parked, _) = crate::routes::floating::park(
            &g,
            None,
            crate::relink::LinkStart::Input((Some(1), 9)),
            egui::pos2(20., 80.),
        )?;
        assert!(switch(&parked, "off").is_err());
        for (mode, count) in [("off", 7), ("on", 12), ("on", 12)] {
            g = switch(&g, mode)?;
            verify_links(&g)?;
            assert_eq!(list(&g["nodes"][1]["inputs"]).len(), count);
            assert_eq!(g["nodes"][1]["widgets_values"], json!([mode]));
            let params = prompt::compile(&g, &cat)?;
            assert_eq!(params["2"]["inputs"]["reference_mask"], json!(["1", 3]));
            assert!(
                VIEWS
                    .iter()
                    .all(|k| params["2"]["inputs"].get(*k).is_none())
            );
        }
        for i in 0..5 {
            connect(&mut g, (0, 5 + i), (1, 7 + i))?;
        }
        assert_eq!(
            prompt::compile(&g, &cat)?["2"]["inputs"],
            api["2"]["inputs"]
        );
        Ok(())
    }
}
