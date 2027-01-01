//! 固定版目录复用隔离服务的声明。扩展版按工作流记录的端口构造，
//! 只检验前端往返，不假定插件如何选图，也不向服务提交执行图。
use super::*;
use crate::{api_import, prompt};

pub(in crate::board) fn catalog(extended: bool) -> V {
    let mut m = json!({
        "input":{"required":{},"optional":{
            "bypass_image":["IMAGE",{"forceInput":true}],
            "bypass_prompts":["STRING",{"forceInput":true}]
        },"hidden":{"selection_data":["STRING",{"default":"{}","forceInput":true}]}},
        "output":["IMAGE","STRING"],"output_name":["images","prompts"],
        "output_is_list":[true,true],"output_node":true
    });
    if extended {
        // 刻意打乱对象顺序，使用声明中的 input_order 还原位置。
        m["input"]["required"] = json!({
            "seed":["INT",{"default":13,"control_after_generate":"increment"}],
            "random_count":["INT",{"default":2}],
            "random_mode":["BOOLEAN",{"default":false}]
        });
        m["input_order"] = json!({"required":["random_mode","random_count","seed"],
            "optional":["bypass_image","bypass_prompts"]});
    }
    json!({(CLASS):m,"IntegerSource":{"input":{"required":{}},"output":["INT"]}})
}

fn sample_api() -> V {
    json!({"1":{"class_type":CLASS,"inputs":{
        "random_mode":true, "random_count":1, "seed":9007199254740991u64,
        "selection_data":r#"{"selections":[{"prompt":"blue sky","extra":8}]}"#,
        "filter_data":r#"{"startTime":null,"endTime":null,"startPage":3}"#,
        "search_query":"blue_sky","search_rating":"general","search_categories":"[]",
        "source":"danbooru","danbooru_gallery_widget":""
    }}})
}

#[test]
fn gallery_api_extended_creation_and_history() -> Result<()> {
    let fixed = catalog(false);
    let ext = catalog(true);
    let n = prompt::create(CLASS, &ext[CLASS], [0., 0.]);
    assert_eq!(
        &list(&n["widgets_values"])[..4],
        &[json!(false), json!(2), json!(13), json!("increment")]
    );
    assert_eq!(n["widgets_values_named"]["selection_data"], "{}");
    assert_eq!(n["widgets_values_named"]["source"], "danbooru");
    assert_eq!(n["size"], json!([780, 938]));
    for cat in [&fixed, &ext] {
        let api = sample_api();
        let mut entry = json!({"outputs":{"1":{"text":["fixture"]}}});
        let doc = api_import::restore_history(&api, cat, &mut entry)?;
        let n = &doc["nodes"][0];
        assert_eq!(entry["outputs"]["1"]["text"][0], "fixture");
        assert_eq!(n["widgets_values"][3], "fixed");
        assert_eq!(n["widgets_values_named"]["seed"], 9007199254740991u64);
        assert_eq!(plan(&doc, 0, &fixed[CLASS])?.saved, 1);
        assert!(
            prompt::compile(&doc, &fixed)
                .unwrap_err()
                .to_string()
                .contains(MISMATCH)
        );
        let mut reopened = parse(&doc.to_string())?;
        assert_eq!(
            prompt::compile(&reopened, &ext)?["1"]["inputs"],
            api["1"]["inputs"]
        );
        assert!(!prompt::next_seeds(&mut reopened, &ext));
        assert_eq!(doc, reopened);
    }
    Ok(())
}

#[test]
fn gallery_api_linked_seed_retains_ports() -> Result<()> {
    let mut api = sample_api();
    api["1"]["inputs"]["seed"] = json!(["2", 0]);
    api["2"] = json!({"class_type":"IntegerSource","inputs":{}});
    let fixed = catalog(false);
    let ext = catalog(true);
    for cat in [&fixed, &ext] {
        let doc = api_import::restore(&api, cat)?;
        verify_links(&doc)?;
        assert_eq!(doc["links"][0][4], 4);
        assert_eq!(doc["nodes"][0]["inputs"][4]["name"], "seed");
        assert_eq!(
            doc["nodes"][0]["widgets_values"][2],
            if fixed_catalog(&cat[CLASS]) { 0 } else { 13 }
        );
        assert!(plan(&doc, 0, &fixed[CLASS]).is_err());
        assert!(prompt::compile(&doc, &fixed).is_err());
        assert_eq!(
            prompt::compile(&doc, &ext)?["1"]["inputs"],
            api["1"]["inputs"]
        );
    }
    Ok(())
}

#[test]
fn gallery_api_unknown_layout_is_not_downgraded() -> Result<()> {
    let mut fixed = catalog(false);
    let ext = catalog(true);
    for cat in [&fixed, &ext] {
        for (key, value) in [
            ("seed", json!(-1)),
            ("random_mode", json!("{}")),
            ("search_query", V::Null),
            ("selection_data", json!("bad")),
            ("control_after_generate", json!("randomize")),
            ("unknown", json!("x")),
        ] {
            let mut api = sample_api();
            api["1"]["inputs"][key] = value;
            assert!(api_import::restore(&api, cat).is_err(), "{key}");
        }
    }
    let basic = json!({"1":{"class_type":CLASS,"inputs":{"selection_data":"{}", "filter_data":"{}", "danbooru_gallery_widget":""}}});
    let doc = api_import::restore(&basic, &fixed)?;
    assert_eq!(
        prompt::compile(&doc, &fixed)?["1"]["inputs"],
        basic["1"]["inputs"]
    );
    assert_eq!(list(&doc["nodes"][0]["widgets_values"]).len(), 3);
    fixed[CLASS]["output_is_list"] = json!([true, false]);
    assert!(api_import::restore(&sample_api(), &fixed).is_err());
    Ok(())
}

/// 先核对实际固定版目录确实不能运行该节点，再只在内存中补充三个已知
/// 输入声明，检验前端展开、恢复和重编译。禁止提交、保存和打印原始参数。
#[test]
fn gallery_api_local_shape_roundtrip() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let url = "http://127.0.0.1:18189";
    if std::env::var("BETTER_CUI_TEST_SERVER").as_deref() != Ok(url) {
        return Ok(());
    }
    let fixed = crate::backend::catalog(url)?;
    ensure!(fixed_catalog(&fixed[CLASS]), "需隔离固定版目录");
    let mut ext = fixed.clone();
    let schema = catalog(true);
    ext[CLASS]["input"]["required"] = schema[CLASS]["input"]["required"].clone();
    ext[CLASS]["input_order"] = schema[CLASS]["input_order"].clone();
    let mut cases = 0;
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&path)?;
        for (idx, n) in list(&doc["nodes"]).iter().enumerate() {
            if plan(&doc, idx, &fixed[CLASS]).is_err() {
                continue;
            }
            ensure!(
                prompt::compile(&doc, &fixed).is_err(),
                "固定版不应接受随机模式"
            );
            let api = prompt::compile(&doc, &ext)?;
            let id = key(&n["id"]);
            let expected = &api[&id]["inputs"];
            ensure!(
                expected["random_mode"] == true && expected["seed"] == n["widgets_values"][2],
                "原始参数不符"
            );
            // 导入完整执行图，包含两条提示词输出和所有下游节点。旧实例 ID
            // 可能被改名，使用唯一的图库类型定位，不能依赖展开后的数组下标。
            for cat in [&fixed, &ext] {
                let restored = api_import::restore(&api, cat)?;
                verify_links(&restored)?;
                let (pos, node) = list(&restored["nodes"])
                    .iter()
                    .enumerate()
                    .find(|(_, x)| x["type"] == CLASS)
                    .context("图库未恢复")?;
                plan(&restored, pos, &fixed[CLASS])?;
                ensure!(
                    list(&node["outputs"][1]["links"]).len()
                        == list(&n["outputs"][1]["links"]).len(),
                    "提示词连线数不符"
                );
                let again = prompt::compile(&restored, &ext)?;
                ensure!(
                    again[&key(&node["id"])]["inputs"] == *expected
                        && again.as_object().unwrap().len() == api.as_object().unwrap().len(),
                    "图库执行图不符"
                );
            }
            ensure!(load(&path)? == doc, "原件改变");
            cases += 1;
        }
    }
    println!(
        "gallery_api_local cases={cases} simulated_schema=true restore_catalogs=2 submitted=0 written=0"
    );
    Ok(())
}

/// 显式的固定列表不允许继承扩展后端的随机默认值。
#[test]
fn gallery_api_legacy_selection_overrides_random_defaults() -> Result<()> {
    let mut ext = catalog(true);
    ext[CLASS]["input"]["required"]["random_mode"][1]["default"] = json!(true);
    let data = sample_api()["1"]["inputs"]["selection_data"].clone();
    let api = json!({"1":{"class_type":CLASS,"inputs":{"selection_data":data,
        "filter_data":"{}", "danbooru_gallery_widget":""}}});
    let doc = api_import::restore(&api, &ext)?;
    let values = &doc["nodes"][0]["widgets_values_named"];
    assert_eq!(values["random_mode"], false);
    assert_eq!(values["control_after_generate"], "fixed");
    let output = prompt::compile(&doc, &ext)?;
    assert_eq!(output["1"]["inputs"]["random_mode"], false);
    assert_eq!(output["1"]["inputs"]["selection_data"], data);
    assert_eq!(
        prompt::compile(&doc, &catalog(false))?["1"]["inputs"],
        api["1"]["inputs"]
    );
    Ok(())
}

#[test]
fn gallery_compact_rejects_unverified_or_wired_random_fields() -> Result<()> {
    let fixed = catalog(false);
    let m = &fixed[CLASS];
    let mut doc = api_import::restore(&sample_api(), &fixed)?;
    doc["nodes"][0]["inputs"]
        .as_array_mut()
        .unwrap()
        .truncate(2);
    assert_eq!(plan(&doc, 0, m)?.saved, 1);
    let mut wrong = doc.clone();
    wrong["nodes"][0]["widgets_values_named"]["seed"] = json!(22);
    assert!(plan(&wrong, 0, m).is_err());
    wrong["nodes"][0]["widgets_values_named"] = V::Null;
    assert!(plan(&wrong, 0, m).is_err());
    doc["links"] = json!([[1, 22, 0, 1, 3, "INT"]]);
    assert!(plan(&doc, 0, m).is_err());
    Ok(())
}

#[test]
fn gallery_saved_categories_are_viewable_but_not_runnable() -> Result<()> {
    let mut api = sample_api();
    api["1"]["inputs"]["selection_data"] = json!("artist,copyright,character,general");
    let fixed = catalog(false);
    let ext = catalog(true);
    for cat in [&fixed, &ext] {
        let doc = api_import::restore(&api, cat)?;
        let n = &doc["nodes"][0];
        assert_eq!(
            n["widgets_values_named"]["selection_data"],
            api["1"]["inputs"]["selection_data"]
        );
        assert!(plan(&doc, 0, &fixed[CLASS]).is_err());
        assert!(prompt::compile(&doc, &ext).is_err());
    }
    Ok(())
}

#[test]
fn gallery_incomplete_random_schema_is_not_fixed() -> Result<()> {
    let cat = catalog(true);
    let doc = api_import::restore(&sample_api(), &cat)?;
    for key in ["random_mode", "random_count", "seed"] {
        for remove in [true, false] {
            let mut bad = cat.clone();
            let required = &mut bad[CLASS]["input"]["required"];
            if remove {
                required.as_object_mut().unwrap().shift_remove(key);
            } else {
                required[key][0] = json!("STRING");
            }
            let n = &doc["nodes"][0];
            assert!(partial_catalog(n, &bad[CLASS]));
            assert!(!mismatch(n, &bad[CLASS]));
            assert_eq!(crate::compat::Report::scan(&doc, &bad).incompatible, 1);
            assert!(
                prompt::compile(&doc, &bad)
                    .unwrap_err()
                    .to_string()
                    .contains(PARTIAL)
            );
            assert!(prompt::compile_outputs(&doc, &bad, &["1".into()]).is_err());
        }
    }
    Ok(())
}

/// 配对节点额外使用 ComfyUI 隐藏的执行图和节点编号，这两项不占用画布控件。
/// 旧版固定画布打开后不能继承新版本的联网默认值。
#[test]
fn paired_draw_tracks_capability_and_preserves_fixed_canvas() -> Result<()> {
    let mut cat = catalog(true);
    let meta = &mut cat[CLASS];
    meta["input"]["hidden"]["execution_graph"] = json!("DYNPROMPT");
    meta["input"]["hidden"]["unique_id"] = json!("UNIQUE_ID");
    meta["input"]["required"]["random_mode"][1] =
        json!({"default":true,"better_cui_draw":1,"better_cui_site":false});
    let mut api = sample_api();
    api["1"]["inputs"]["selection_data"] = json!("{}");
    api["1"]["inputs"]["search_query"] = json!("");
    api["1"]["inputs"]["search_rating"] = json!("general,sensitive,questionable,explicit");
    let doc = api_import::restore(&api, &cat)?;
    let node = &doc["nodes"][0];
    assert!(prompt::compile(&doc, &cat).is_err());
    assert_eq!(
        paired_notice(node, &cat[CLASS]),
        Some("配对图库 · 请先添加候选")
    );
    cat[CLASS]["input"]["required"]["random_mode"][1]["better_cui_site"] = json!(true);
    assert_eq!(
        prompt::compile(&doc, &cat)?["1"]["inputs"],
        api["1"]["inputs"]
    );
    assert!(
        paired_notice(node, &cat[CLASS])
            .unwrap()
            .contains("不限标签和分级")
    );
    let basic = json!({"1":{"class_type":CLASS,"inputs":{"selection_data":"{}","filter_data":"{}","danbooru_gallery_widget":""}}});
    let original = api_import::restore(&basic, &catalog(false))?;
    let fixed = prompt::compile(&original, &cat)?;
    assert_eq!(fixed["1"]["inputs"]["random_mode"], false);
    assert_eq!(fixed["1"]["inputs"]["seed"], 0);
    Ok(())
}
