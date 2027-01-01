//! 只用合成目录和虚构文件名，覆盖工作流、执行图和画布，不访问模型文件。
use super::tests::{gesture, text_control, tick};
use super::*;

const CLASS: &str = "Power Lora Loader (rgthree)";
const HEADER: &str = "PowerLoraLoaderHeaderWidget";
const BUTTON: &str = "➕ Add Lora";

fn catalog() -> V {
    json!({
        "Source":{"input":{"required":{}},"output":["MODEL","CLIP"]},
        (CLASS):{"input":{"required":{},"optional":{"model":["MODEL"],"clip":["CLIP"]}},
                 "output":["MODEL","CLIP"]},
        "Output":{"input":{"required":{"model":["MODEL"],"clip":["CLIP"]}},"output_node":true}
    })
}

fn workflow() -> Result<V> {
    let c = catalog();
    let mut doc = empty_workflow();
    for (x, class) in ["Source", CLASS, "Output"].into_iter().enumerate() {
        insert(
            &mut doc,
            prompt::create(class, &c[class], [x as f32 * 420., 0.]),
        )?;
    }
    for i in 0..=1 {
        connect(&mut doc, (0, i), (1, i))?;
        connect(&mut doc, (1, i), (2, i))?;
    }
    let n = &mut doc["nodes"][1];
    n["properties"]["Show Strengths"] = json!("Separate Model & Clip");
    n["widgets_values"] = json!([{},{"type":HEADER},
        {"on":true,"lora":"组合/a.safetensors","strength":0,"strengthTwo":-0.5,"extra":{"id":91}},
        {"on":false,"lora":"b.safetensors","strength":1.2,"strengthTwo":0},
        {"on":true,"lora":"c.safetensors","strength":-0.25,"strengthTwo":null},
        {}, ""]);
    verify_links(&doc)?;
    Ok(doc)
}

#[test]
fn power_lora_dynamic_inputs_and_dual_strengths() -> Result<()> {
    let c = catalog();
    let doc = workflow()?;
    let original = doc.clone();
    let api = prompt::compile(&doc, &c)?;
    let input = &api["2"]["inputs"];
    assert_eq!(input["model"], json!(["1", 0]));
    assert_eq!(input["clip"], json!(["1", 1]));
    let rows = &doc["nodes"][1]["widgets_values"];
    assert_eq!(input["lora_1"], rows[2]);
    assert_eq!(input["lora_2"], rows[3]);
    assert_eq!(input["lora_3"]["strengthTwo"], 1);
    assert_eq!(input[HEADER], rows[1]);
    assert_eq!(input[BUTTON], "");
    assert_eq!(input.as_object().unwrap().len(), 7);
    let restored = crate::api_import::restore(&api, &c)?;
    verify_links(&restored)?;
    assert_eq!(prompt::compile(&restored, &c)?, api);
    assert_eq!(doc, original);
    Ok(())
}

#[test]
fn power_lora_single_ignores_stale_clip_and_keeps_order() -> Result<()> {
    let c = catalog();
    let mut doc = workflow()?;
    let n = &mut doc["nodes"][1];
    n["properties"]["Show Strengths"] = json!("Single Strength");
    n["widgets_values"][1]["annotation"] = json!("header data");
    let clip = n["inputs"][1]["link"].clone();
    disconnect(&mut doc, &clip);
    let original = doc.clone();
    let api = prompt::compile(&doc, &c)?;
    let input = &api["2"]["inputs"];
    assert_eq!(input[HEADER]["annotation"], "header data");
    assert!(input.get("clip").is_none());
    for i in 1..=3 {
        let row = &input[format!("lora_{i}")];
        assert!(row.get("strengthTwo").is_none());
        assert_eq!(
            row["lora"],
            original["nodes"][1]["widgets_values"][i + 1]["lora"]
        );
    }
    assert_eq!(input["lora_2"]["on"], false);
    assert_eq!(input["lora_1"]["extra"]["id"], 91);
    assert_eq!(doc, original);
    let restored = crate::api_import::restore(&api, &c)?;
    assert_eq!(prompt::compile(&restored, &c)?, api);
    Ok(())
}

#[test]
fn power_lora_api_sparse_keys_mixed_weights() -> Result<()> {
    let c = catalog();
    let api = json!({"9":{"class_type":CLASS,"inputs":{
        "lora_11":{"lora":"first.safetensors","on":true,"strength":0.3},
        "lora_2":{"lora":"second.safetensors","on":false,"strength":0.6,"strengthTwo":0},
        "lora_5":{"lora":"third.safetensors","on":true,"strength":-1.5,"strengthTwo":null}
    }}});
    let doc = crate::api_import::restore(&api, &c)?;
    let out = prompt::export_graph(&doc, &c)?;
    let input = &out["9"]["inputs"];
    assert_eq!(input["lora_1"]["lora"], "first.safetensors");
    assert_eq!(input["lora_1"]["strengthTwo"], 0.3);
    assert_eq!(input["lora_2"]["strengthTwo"], 0);
    assert_eq!(input["lora_3"]["strengthTwo"], -1.5);
    assert_eq!(input.as_object().unwrap().len(), 3);
    assert_eq!(
        doc["nodes"][0]["properties"]["Show Strengths"],
        "Separate Model & Clip"
    );
    let mut bad = api;
    bad["9"]["inputs"]["future_input"] = json!(17);
    assert!(crate::api_import::restore(&bad, &c).is_err());
    Ok(())
}

#[test]
fn power_lora_rejects_orphaned_input_edges() -> Result<()> {
    let c = catalog();
    let doc = workflow()?;
    for damage in [
        "missing",
        "cleared",
        "wrong",
        "duplicate",
        "shared_id",
        "foreign",
    ] {
        let mut next = doc.clone();
        let clip = next["nodes"][1]["inputs"][1]["link"].clone();
        let edge = list(&next["links"])
            .iter()
            .position(|l| slot(l, 0) == &clip)
            .unwrap();
        match damage {
            "missing" => {
                next["nodes"][1]["inputs"].as_array_mut().unwrap().pop();
            }
            "cleared" => next["nodes"][1]["inputs"][1]["link"] = V::Null,
            "wrong" => next["links"][edge][4] = json!(3),
            "duplicate" => {
                let extra = next["links"][edge].clone();
                next["links"].as_array_mut().unwrap().push(extra);
            }
            "shared_id" => {
                let model = next["nodes"][1]["inputs"][0]["link"].clone();
                next["links"][edge][0] = model.clone();
                next["nodes"][1]["inputs"][1]["link"] = model;
            }
            "foreign" => next["links"][edge][3] = json!(8),
            _ => unreachable!(),
        }
        let error = format!("{:#}", prompt::compile(&next, &c).unwrap_err());
        assert!(
            error.contains("#2") && error.contains("model/clip"),
            "{damage}: {error}"
        );
        assert!(prompt::compile_outputs(&next, &c, &["3".into()]).is_err());
    }
    let mut object = doc.clone();
    for l in object["links"].as_array_mut().unwrap() {
        *l = json!({"id":l[0],"origin_id":l[1],"origin_slot":l[2],"target_id":l[3],"target_slot":l[4],"type":l[5]});
    }
    assert_eq!(prompt::compile(&doc, &c)?, prompt::compile(&object, &c)?);
    Ok(())
}

#[test]
fn power_lora_zero_keys_survive_import_save_and_edit() -> Result<()> {
    let c = catalog();
    let api = json!({
        "1":{"class_type":"Source","inputs":{}},
        "2":{"class_type":CLASS,"inputs":{
            "lora_9":{"on":true,"lora":"a.safetensors","strength":0.3,"strengthTwo":0},
            "clip":["1",1],
            "lora_0":{"on":false,"lora":"b.safetensors","strength":0,"strengthTwo":-0.5},
            "model":["1",0],
            "lora_4":{"on":true,"lora":"a.safetensors","strength":0.3,"strengthTwo":0}
        }}
    });
    let doc = crate::api_import::restore(&api, &c)?;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("power.json");
    crate::graph::save(&doc, &file)?;
    let reopened = crate::graph::load(&file)?;
    verify_links(&reopened)?;
    let out = prompt::export_graph(&reopened, &c)?;
    let input = &out["2"]["inputs"];
    assert_eq!(input, &api["2"]["inputs"]);
    let keys: Vec<_> = input
        .as_object()
        .unwrap()
        .keys()
        .filter(|k| k.starts_with("lora_"))
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["lora_9", "lora_0", "lora_4"]);
    let mut app = App::new(reopened, None, String::new());
    app.catalog = c;
    let mut n = app.doc["nodes"][1].clone();
    n["widgets_values"][1]["strength"] = json!(-0.25);
    app.apply_widgets(1, n, &[])?;
    let out = prompt::export_graph(&app.doc, &app.catalog)?;
    assert_eq!(out["2"]["inputs"]["lora_0"]["strength"], -0.25);
    assert_eq!(out["2"]["inputs"]["lora_0"]["strengthTwo"], -0.5);
    assert_eq!(out["2"]["inputs"]["lora_4"], api["2"]["inputs"]["lora_4"]);
    assert_eq!(app.doc["links"], doc["links"]);
    app.history(false);
    assert_eq!(app.doc, doc);
    let mut n = app.doc["nodes"][1].clone();
    n["widgets_values"].as_array_mut().unwrap().swap(0, 1);
    app.apply_widgets(1, n, &[])?;
    let out = prompt::export_graph(&app.doc, &app.catalog)?;
    assert_eq!(out["2"]["inputs"]["lora_9"], api["2"]["inputs"]["lora_0"]);
    assert_eq!(out["2"]["inputs"]["lora_0"], api["2"]["inputs"]["lora_9"]);
    let mut n = app.doc["nodes"][1].clone();
    n["widgets_values"].as_array_mut().unwrap().truncate(1);
    app.apply_widgets(1, n, &[])?;
    let out = prompt::export_graph(&app.doc, &app.catalog)?;
    assert_eq!(out["2"]["inputs"]["lora_0"], api["2"]["inputs"]["lora_0"]);
    assert_eq!(out["2"]["inputs"].as_object().unwrap().len(), 3);
    let single = crate::api_import::restore(&out, &app.catalog)?;
    assert_eq!(prompt::export_graph(&single, &app.catalog)?, out);
    assert_eq!(app.doc["links"], doc["links"]);
    let mut bad = api;
    bad["2"]["inputs"]["lora_00"] = bad["2"]["inputs"]["lora_0"].clone();
    assert!(crate::api_import::restore(&bad, &app.catalog).is_err());
    Ok(())
}

#[test]
fn power_lora_new_node_cached_directory() -> Result<()> {
    let mut c = catalog();
    c["LoraLoader"] =
        json!({"input":{"required":{"lora_name":[["a.safetensors", "nested/b.safetensors"]]}}});
    let mut doc = empty_workflow();
    insert(&mut doc, prompt::create(CLASS, &c[CLASS], [0., 0.]))?;
    let ctx = egui::Context::default();
    let mut a = App::new(doc.clone(), None, String::new());
    a.catalog = c;
    a.canvas.selected = vec![0];
    a.inspector = true;
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let button = text_control(&ctx, &mut a, "从目录添加", 900.);
    gesture(&ctx, &mut a, button, button);
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let choice = text_control(&ctx, &mut a, "nested/b.safetensors", 700.);
    gesture(&ctx, &mut a, choice, choice);
    assert_eq!(a.undo.len(), 1);
    let api = prompt::export_graph(&a.doc, &a.catalog)?;
    assert_eq!(
        api["1"]["inputs"]["lora_1"],
        json!({"on":true,"lora":"nested/b.safetensors","strength":1})
    );
    a.history(false);
    assert_eq!(a.doc, doc);
    Ok(())
}

#[test]
fn power_lora_rejects_unknown_layout_and_catalog_atomically() -> Result<()> {
    for case in [
        "mode",
        "row",
        "control",
        "named",
        "catalog",
        "port",
        "name",
        "placeholder",
    ] {
        let mut c = catalog();
        let mut doc = workflow()?;
        let n = &mut doc["nodes"][1];
        match case {
            "mode" => n["properties"]["Show Strengths"] = json!("Future Mode"),
            "row" => n["widgets_values"][3]["strength"] = json!("1.0"),
            "control" => n["widgets_values"][5] = json!({"type":"future"}),
            "named" => n["widgets_values_named"] = json!({"lora_4":n["widgets_values"][2]}),
            "catalog" => c[CLASS]["input"]["optional"]["extra"] = json!(["STRING"]),
            "port" => n["inputs"][1]["name"] = json!("lora_1"),
            "name" => n["widgets_values"][2]["lora"] = json!(""),
            "placeholder" => n["properties"]["better_cui_api_placeholder"] = json!(true),
            _ => unreachable!(),
        }
        let original = doc.clone();
        assert!(prompt::compile(&doc, &c).is_err(), "{case}");
        let mut a = App::new(doc, None, String::new());
        a.catalog = c;
        if case != "name" {
            let mut change = a.doc["nodes"][1].clone();
            change["widgets_values"][2]["on"] = json!(false);
            assert!(a.apply_widgets(1, change, &[]).is_err(), "{case}");
        }
        assert!(a.doc == original && a.undo.is_empty(), "{case}");
    }
    Ok(())
}

#[test]
fn power_lora_pointer_edit_named_copy_and_undo() -> Result<()> {
    let mut doc = workflow()?;
    let n = &mut doc["nodes"][1];
    n["properties"]["third_party"] = json!({"source":"keep"});
    n["widgets_values_named"] = json!({
        "lora_1":n["widgets_values"][2], "lora_2":n["widgets_values"][3],
        "lora_3":n["widgets_values"][4], "keep":[1,2]
    });
    let ctx = egui::Context::default();
    let mut a = App::new(doc.clone(), None, String::new());
    a.inspector = false;
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let pt = egui::pos2(535., 76.) * a.canvas.zoom + a.canvas.offset;
    gesture(&ctx, &mut a, pt, pt);
    assert!(a.inspector && a.widget.is_none() && a.canvas.selected == [1]);
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    assert!(a.doc == doc && a.undo.is_empty());
    let click = |a: &mut App, label: &str| {
        let point = text_control(&ctx, a, label, 900.);
        gesture(&ctx, a, point, point);
    };
    click(&mut a, "下移");
    let n = &a.doc["nodes"][1];
    assert_eq!(n["widgets_values"][3]["extra"]["id"], 91);
    assert_eq!(n["widgets_values_named"]["lora_2"], n["widgets_values"][3]);
    assert_eq!(n["widgets_values_named"]["keep"], json!([1, 2]));
    assert_eq!(n["properties"], doc["nodes"][1]["properties"]);
    assert_eq!(a.undo.len(), 1);
    a.history(false);
    assert_eq!(a.doc, doc);
    click(&mut a, "全部启用");
    assert_eq!(a.doc["nodes"][1]["widgets_values"][3]["on"], true);
    click(&mut a, "分别设置模型");
    let api = prompt::compile(&a.doc, &catalog())?;
    assert!(api["2"]["inputs"]["lora_1"].get("strengthTwo").is_none());
    click(&mut a, "新增空行");
    assert_eq!(a.doc["nodes"][1]["widgets_values"][5]["on"], false);
    assert_eq!(a.doc["nodes"][1]["widgets_values"][6], json!({}));
    click(&mut a, "移除");
    assert_eq!(
        a.doc["nodes"][1]["widgets_values"][2]["lora"],
        "b.safetensors"
    );
    assert!(
        a.doc["nodes"][1]["widgets_values_named"]
            .get("lora_4")
            .is_none()
    );
    assert_eq!(a.doc["links"], doc["links"]);
    verify_links(&a.doc)?;
    Ok(())
}
