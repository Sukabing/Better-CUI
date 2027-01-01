//! 参考图只决定目标尺寸。API 导入、画布切换和再次编译都必须保留主图类型。
use super::*;
use crate::{
    api_import,
    graph::{connect, disconnect, verify_links},
};

fn catalog() -> V {
    json!({
        "Images":{"input":{"required":{}},"output":["IMAGE","MASK","COMBO"]},
        "ResizeImageMaskNode":{
            "input":{"required":{
                "input":["COMFY_MATCHTYPE_V3",{"template":{"template_id":"input_type","allowed_types":"IMAGE,MASK"}}],
                "resize_type":[TYPE,{"options":[
                    {"key":"scale dimensions","inputs":{"required":{
                        "width":["INT",{"default":512}],"height":["INT",{"default":512}],
                        "crop":["COMBO",{"options":["disabled","center"],"default":"center"}]
                    }}},
                    {"key":"match size","inputs":{"required":{
                        "match":["IMAGE,MASK",{}],
                        "crop":["COMBO",{"options":["disabled","center"],"default":"center"}]
                    }}}
                ]}],
                "scale_method":["COMBO",{"options":["area","bilinear"]}]
            }},
            "input_order":{"required":["input","resize_type","scale_method"]},
            "output":["COMFY_MATCHTYPE_V3"],"output_matchtypes":["input_type"]
        },
        "Sink":{"input":{"required":{"source":["*",{}]}},"output_node":true,"output":[]}
    })
}

#[test]
fn reference_size_roundtrip_and_branch_switch() -> Result<()> {
    let cat = catalog();
    let m = &cat["ResizeImageMaskNode"];
    let change = |g: &V, mode: &str| {
        let mut n = g["nodes"][1].clone();
        let keys = prompt::names(&n, m);
        n["widgets_values"][0] = json!(mode);
        changed(g, 1, n, m, &keys)
    };
    for (main, reference, kind) in [(0, 1, "IMAGE"), (1, 0, "MASK")] {
        let api = json!({
            "1":{"class_type":"Images","inputs":{}},
            "2":{"class_type":"ResizeImageMaskNode","inputs":{
                "input":["1",main],"resize_type":"match size","resize_type.match":["1",reference],
                "resize_type.crop":"disabled","scale_method":"area"}},
            "3":{"class_type":"Sink","inputs":{"source":["2",0]}}
        });
        let mut g = api_import::restore(&api, &cat)?;
        verify_links(&g)?;
        let node = &g["nodes"][1];
        let names: Vec<_> = list(&node["inputs"])
            .iter()
            .map(|p| text(&p["name"]))
            .collect();
        assert_eq!(
            names,
            [
                "input",
                "resize_type",
                "resize_type.match",
                "resize_type.crop",
                "scale_method"
            ]
        );
        assert!(node["inputs"][2]["widget"].is_null());
        assert_eq!(node["inputs"][2]["type"], "IMAGE,MASK");
        assert_eq!(node["outputs"][0]["type"], kind);
        assert_eq!(
            prompt::compile(&g, &cat)?["2"]["inputs"],
            api["2"]["inputs"]
        );
        assert!(change(&g, "scale dimensions").is_err());
        let link = node["inputs"][2]["link"].clone();
        disconnect(&mut g, &link);
        assert!(
            prompt::compile(&g, &cat)
                .unwrap_err()
                .to_string()
                .contains("resize_type.match")
        );
        // 用另一条有效接线检查动态端口前后移位时不会把尾部参数接到裁剪方式。
        connect(&mut g, (0, 2), (1, 4))?;
        for mode in ["scale dimensions", "match size"] {
            g = change(&g, mode)?;
            verify_links(&g)?;
            let ports = list(&g["nodes"][1]["inputs"]);
            assert_eq!(
                ports.iter().any(|p| p["name"] == "resize_type.match"),
                mode == "match size"
            );
            assert!(!ports.iter().find(|p| p["name"] == "scale_method").unwrap()["link"].is_null());
        }
        connect(&mut g, (0, reference), (1, 2))?;
        verify_links(&g)?;
        assert_eq!(g["nodes"][1]["outputs"][0]["type"], kind);
        let compiled = prompt::compile(&g, &cat)?;
        assert_eq!(
            compiled["2"]["inputs"]["resize_type.match"],
            json!(["1", reference])
        );
        assert_eq!(compiled["2"]["inputs"]["scale_method"], json!(["1", 2]));
    }
    Ok(())
}
