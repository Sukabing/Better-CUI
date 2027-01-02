//! 双击与断线走真实画布命中，执行图另与本机原版前端双向对照。
use super::tests::{gesture, tick};
use super::*;
use crate::primitive::{CLASS, meta};
use egui::Context as Egui;

fn socket(a: &App, idx: usize, port: usize) -> egui::Pos2 {
    let g = crate::canvas::Geometry::new(a.g(), &a.catalog, subgraphs(&a.doc));
    g.socket_position(idx, false, port).unwrap() * a.canvas.zoom + a.canvas.offset
}

#[test]
fn primitive_dbl_click_and_disconnect() -> Result<()> {
    let ctx = Egui::default();
    let mut a = App::new(parse(crate::SAMPLE)?, None, String::new());
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let doc = a.doc.clone();
    let p = socket(&a, 0, 0);
    gesture(&ctx, &mut a, p, p);
    assert!(a.doc == doc && a.widget.is_none());
    gesture(&ctx, &mut a, p, p);
    assert_eq!(a.doc["nodes"][6]["type"], CLASS, "{}", a.status);
    assert_eq!(a.doc["nodes"][6]["widgets_values"], json!([768, "fixed"]));
    assert_eq!(a.canvas.selected, [6]);
    assert_eq!(a.undo.len(), 1);
    verify_links(a.g())?;
    let created = a.doc.clone();
    a.history(false);
    assert!(a.doc == doc);
    a.history(true);
    assert_eq!(a.doc, created);
    // 点击连接中的输入时只断一次。下一击不能被识别为对空插槽的第二次点击。
    for _ in 0..40 {
        tick(&ctx, &mut a, vec![]);
    }
    for _ in 0..2 {
        gesture(&ctx, &mut a, p, p);
    }
    assert_eq!(list(&a.doc["nodes"]).len(), 7);
    assert!(a.g()["nodes"][0]["inputs"][0]["link"].is_null());
    assert_eq!(a.g()["nodes"][6]["outputs"][0]["type"], "*");
    a.action(Action::Connect((Some(6), 0), (Some(2), 0)))?;
    assert_eq!(a.g()["nodes"][6]["outputs"][0]["type"], "FLOAT");
    verify_links(a.g())?;
    Ok(())
}

#[test]
fn primitive_shared_undo_limits_and_branches() -> Result<()> {
    let mut a = App::new(parse(crate::SAMPLE)?, None, String::new());
    a.catalog = json!({"EmptyImage":{"input":{"required":{"width":["INT",{"min":1,"max":2048}],"height":["INT",{"min":1,"max":820}],"batch_size":["INT",{"max":64}],"color":["INT"]}}}});
    a.action(Action::ExtractParameter(0, 0))?;
    a.action(Action::Connect((Some(6), 0), (Some(1), 1)))?;
    let before = a.doc.clone();
    let mut node = a.doc["nodes"][6].clone();
    node["widgets_values"] = json!([819, "increment"]);
    a.apply_widgets(6, node, &[])?;
    assert_eq!(a.doc["nodes"][0]["widgets_values"][0], 819);
    assert_eq!(a.doc["nodes"][1]["widgets_values"][1], 819);
    let mut queued = a.doc.clone();
    let unused = std::collections::BTreeSet::from(["3".into()]);
    assert!(!prompt::advance_seeds(
        &mut queued,
        &a.catalog,
        Some(&unused)
    ));
    let used = std::collections::BTreeSet::from(["1".into(), "2".into()]);
    assert!(prompt::advance_seeds(&mut queued, &a.catalog, Some(&used)));
    assert_eq!(queued["nodes"][6]["widgets_values_named"]["value"], 820);
    assert_eq!(queued["nodes"][0]["widgets_values"][0], 820);
    assert_eq!(queued["nodes"][1]["widgets_values"][1], 820);
    assert!(!prompt::advance_seeds(&mut queued, &a.catalog, None));
    let edits = a.undo.len();
    let committed = a.doc.clone();
    assert!(
        a.action(Action::Connect((Some(6), 0), (Some(1), 2)))
            .is_err()
    );
    assert!(a.doc == committed && a.undo.len() == edits);
    a.history(false);
    assert_eq!(a.doc, before);
    a.history(true);
    assert_eq!(a.doc, committed);
    Ok(())
}

fn rerouted_width() -> Result<App> {
    let mut doc = parse(include_str!("../../examples/primitive.json"))?;
    let before = doc.clone();
    let route = insert(&mut doc, legacy::create([-64., 128.]))?;
    connect(&mut doc, (6, 0), (route, 0))?;
    connect(&mut doc, (route, 0), (1, 0))?;
    legacy::after_links(&mut doc, &before);
    verify_links(&doc)?;
    Ok(App::new(doc, None, String::new()))
}

#[test]
fn primitive_reroute_shared_width_and_undo() -> Result<()> {
    let mut a = rerouted_width()?;
    let original = a.doc.clone();
    let catalog = json!({
        "EmptyImage": {}, "SolidMask": {}, "FeatherMask": {},
        "ImageCompositeMasked": {}, "PreviewImage": {"output_node":true}
    });
    let api = prompt::export_graph(&a.doc, &catalog)?;
    assert_eq!(api["2"]["inputs"]["width"], 768);
    let mut node = a.doc["nodes"][6].clone();
    node["widgets_values"][0] = json!(640);
    a.apply_widgets(6, node, &[])?;
    assert!(meta(a.g(), &a.doc["nodes"][6], &a.catalog).is_some());
    assert_eq!(a.undo.len(), 1);
    let api = prompt::export_graph(&a.doc, &catalog)?;
    assert_eq!(api.as_object().unwrap().len(), 6);
    for (index, slot) in [(0, 0), (1, 0), (2, 1)] {
        assert_eq!(a.doc["nodes"][index]["widgets_values"][slot], 640);
        assert_eq!(api[(index + 1).to_string()]["inputs"]["width"], 640);
    }
    assert_eq!(a.doc["nodes"][8], original["nodes"][8]);
    assert_eq!(a.doc["links"], original["links"]);
    let edited = a.doc.clone();
    a.history(false);
    assert_eq!(a.doc, original);
    a.history(true);
    assert_eq!(a.doc, edited);
    Ok(())
}

#[test]
fn primitive_reroute_branches_advance_once_for_real_consumers() -> Result<()> {
    let mut a = rerouted_width()?;
    let second = insert(&mut a.doc, legacy::create([-42., 320.]))?;
    a.action(Action::Connect((Some(8), 0), (Some(second), 0)))?;
    a.action(Action::Connect((Some(second), 0), (Some(2), 1)))?;
    verify_links(a.g())?;
    a.doc["nodes"][1]["widgets_values_named"] = json!({"width":768,"extra":"keep"});
    a.doc["nodes"][2]["widgets_values"] = json!({"value":0.67,"width":768,"height":512});
    let mut node = a.doc["nodes"][6].clone();
    node["widgets_values"] = json!([640, "increment"]);
    a.apply_widgets(6, node, &[])?;
    for ids in [vec!["2"], vec!["3"], vec!["1", "2", "3"]] {
        let mut queued = a.doc.clone();
        let used = ids.into_iter().map(String::from).collect();
        assert!(prompt::advance_seeds(&mut queued, &a.catalog, Some(&used)));
        assert_eq!(queued["nodes"][6]["widgets_values_named"]["value"], 641);
        assert_eq!(queued["nodes"][0]["widgets_values"][0], 641);
        assert_eq!(queued["nodes"][1]["widgets_values"][0], 641);
        assert_eq!(
            queued["nodes"][1]["widgets_values_named"],
            json!({"width":641,"extra":"keep"})
        );
        assert_eq!(queued["nodes"][2]["widgets_values"]["width"], 641);
    }
    for ids in [vec!["7", "9", "10"], vec!["3"]] {
        let mut queued = a.doc.clone();
        queued["nodes"][2]["mode"] = json!(2);
        let before = queued.clone();
        let unused = ids.into_iter().map(String::from).collect();
        assert!(!prompt::advance_seeds(
            &mut queued,
            &a.catalog,
            Some(&unused)
        ));
        assert_eq!(queued, before);
    }
    Ok(())
}

#[test]
fn primitive_reroute_attach_from_either_end_and_keep_link_ids() -> Result<()> {
    for source_first in [true, false] {
        let mut doc = parse(crate::SAMPLE)?;
        doc["version"] = json!(1);
        for edge in doc["links"].as_array_mut().unwrap() {
            let mut object = json!({});
            for i in 0..6 {
                set_slot(&mut object, i, slot(edge, i).clone());
            }
            *edge = object;
        }
        let primitive = insert(&mut doc, crate::primitive::empty([-290., 100.]))?;
        let route = insert(&mut doc, legacy::create([-50., 120.]))?;
        let mut a = App::new(doc, None, String::new());
        let start = Action::Connect((Some(primitive), 0), (Some(route), 0));
        let end = Action::Connect((Some(route), 0), (Some(0), 0));
        for action in if source_first {
            [start, end]
        } else {
            [end, start]
        } {
            a.action(action)?;
            verify_links(a.g())?;
        }
        assert_eq!(a.doc["nodes"][primitive]["outputs"][0]["type"], "INT");
        assert_eq!(
            a.doc["nodes"][primitive]["widgets_values"],
            json!([768, "fixed"])
        );
        assert_eq!(a.doc["nodes"][route]["outputs"][0]["type"], "INT");
        let before = a.doc.clone();
        a.action(Action::Connect((Some(route), 0), (Some(1), 1)))?;
        assert_eq!(a.doc["nodes"][1]["widgets_values"][1], 768);
        assert_eq!(a.undo.len(), 3);
        verify_links(a.g())?;
        a.history(false);
        assert_eq!(a.doc, before);
    }
    Ok(())
}

#[test]
fn primitive_reroute_never_guesses_different_initial_values() -> Result<()> {
    let mut doc = parse(crate::SAMPLE)?;
    let primitive = insert(&mut doc, crate::primitive::empty([-290., 100.]))?;
    let route = insert(&mut doc, legacy::create([-50., 120.]))?;
    let mut a = App::new(doc, None, String::new());
    a.action(Action::Connect((Some(route), 0), (Some(0), 0)))?;
    a.action(Action::Connect((Some(route), 0), (Some(1), 1)))?;
    let before = a.doc.clone();
    let attach = || Action::Connect((Some(primitive), 0), (Some(route), 0));
    assert!(a.action(attach()).is_err());
    assert!(a.doc == before && a.undo.len() == 2);
    a.doc["nodes"][1]["widgets_values"][1] = json!(768);
    a.action(attach())?;
    assert_eq!(a.doc["nodes"][primitive]["widgets_values"][0], 768);
    verify_links(a.g())?;
    Ok(())
}

#[test]
fn primitive_reroute_rejects_attach_without_mutation() -> Result<()> {
    let mut a = rerouted_width()?;
    a.catalog = json!({"EmptyImage":{"input":{"required":{
        "width":["INT"],"height":["INT"],"batch_size":["INT",{"max":64}],"color":["INT"]
    }}}});
    // 端口均为整数，接线本身可以成立，但参数值 768 超出了新控件的上限。
    let before = a.doc.clone();
    assert!(
        a.action(Action::Connect((Some(8), 0), (Some(0), 2)))
            .is_err()
    );
    assert!(a.doc == before && a.undo.is_empty());
    // 已损坏的原图不能凭输入里残留的边号把错误的来源写进新下游。
    a.doc["nodes"][8]["inputs"][0]["link"] = V::Null;
    let missing = a.doc.clone();
    assert!(
        a.action(Action::Connect((Some(8), 0), (Some(0), 1)))
            .is_err()
    );
    assert!(a.doc == missing && a.undo.is_empty());
    a.doc = before;
    let link = a.doc["nodes"][8]["inputs"][0]["link"].clone();
    let edge = a.doc["links"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|e| slot(e, 0) == &link)
        .unwrap();
    set_slot(edge, 2, json!(1));
    let before = a.doc.clone();
    assert!(
        a.action(Action::Connect((Some(8), 0), (Some(0), 1)))
            .is_err()
    );
    assert!(a.doc == before && a.undo.is_empty());
    Ok(())
}

#[test]
fn primitive_reroute_invalid_branches_are_atomic() -> Result<()> {
    for case in [
        "dangling",
        "cycle",
        "ambiguous",
        "type",
        "disabled",
        "extra port",
        "range",
    ] {
        let mut a = rerouted_width()?;
        a.doc["nodes"][6]["widgets_values"][1] = json!("increment");
        match case {
            "dangling" => a.doc["nodes"][8]["outputs"][0]["links"] = json!([99]),
            "cycle" => {
                let edge = a.doc["links"].as_array_mut().unwrap().last_mut().unwrap();
                set_slot(edge, 3, json!(9));
            }
            "ambiguous" => {
                a.doc["links"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!([99, 8, 0, 9, 0, "INT"]));
            }
            "type" => a.doc["nodes"][8]["outputs"][0]["type"] = json!("FLOAT"),
            "disabled" => a.doc["nodes"][8]["mode"] = json!(2),
            "extra port" => a.doc["nodes"][8]["inputs"]
                .as_array_mut()
                .unwrap()
                .push(json!({})),
            "range" => {
                a.doc["nodes"][1]["type"] = json!("Tiny");
                a.catalog = json!({"Tiny":{"input":{"required":{"width":["INT",{"min":20000}]}}}});
            }
            _ => unreachable!(),
        }
        let original = a.doc.clone();
        let mut node = a.doc["nodes"][6].clone();
        node["widgets_values"][0] = json!(640);
        assert!(a.apply_widgets(6, node, &[]).is_err(), "{case}");
        assert!(
            !prompt::advance_seeds(&mut a.doc, &a.catalog, None),
            "{case}"
        );
        assert!(a.doc == original && a.undo.is_empty(), "{case}");
    }
    Ok(())
}

/// 浏览器和 Rust 各自从同一个原始输入创建、改值、推进和重存，互不使用对方结果。
#[test]
fn primitive_browser_bridge() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_PRIMITIVE_CASES") else {
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    let cases: V = serde_json::from_slice(&std::fs::read(dir.join("input.json"))?)?;
    let catalog = crate::compat::read_catalog(&dir.join("catalog.json"))?;
    let mut a = App::new(empty_workflow(), None, String::new());
    a.catalog = catalog;
    let mut results = vec![];
    for c in list(&cases) {
        let doc = validate(c["doc"].clone())?;
        a.doc = doc.clone();
        a.undo.clear();
        let i = list(&a.doc["nodes"])
            .iter()
            .position(|n| key(&n["id"]) == key(&c["id"]))
            .context("缺少目标")?;
        let port = list(&a.g()["nodes"][i]["inputs"])
            .iter()
            .position(|p| p["name"] == c["field"])
            .context("缺少插槽")?;
        a.action(Action::ExtractParameter(i, port))?;
        let source = *a.canvas.selected.last().unwrap();
        let initial = a.g()["nodes"][source].clone();
        let m = meta(a.g(), &initial, &a.catalog).context("缺少参数规则")?;
        let fields = prompt::names(&initial, &m);
        let mut n = initial.clone();
        n["widgets_values"][0] = c["value"].clone();
        if !c["policy"].is_null() {
            n["widgets_values"][1] = c["policy"].clone();
        }
        a.apply_widgets(source, n, &fields)?;
        verify_links(a.g())?;
        let api = prompt::export_graph(&a.doc, &a.catalog)?;
        let mut advanced = a.doc.clone();
        prompt::advance_seeds(&mut advanced, &a.catalog, None);
        let mut original = validate(c["browser"].clone())?;
        ensure!(
            prompt::export_graph(&original, &a.catalog)? == api,
            "原版加载后执行图不一致 {}",
            c["field"]
        );
        prompt::advance_seeds(&mut original, &a.catalog, None);
        results.push(json!({"doc":a.doc,"initial":initial,"api":api,"next":advanced["nodes"][source],"original_next":original["nodes"][source]}));
        a.history(false);
        a.history(false);
        assert!(a.doc == doc);
    }
    write_new_json(&dir.join("result.json"), &V::Array(results))?;
    Ok(())
}

/// 在真实工作流副本中逐个提取未连线的标准参数。原本可编译的图要求执行图
/// 完全不变。测试中的原件、路径、控件值及执行图均不上传也不写入日志。
#[test]
fn primitive_local_roundtrip() -> Result<()> {
    let (Some(dir), Ok(base)) = (
        std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS"),
        std::env::var("BETTER_CUI_TEST_SERVER"),
    ) else {
        return Ok(());
    };
    ensure!(base == "http://127.0.0.1:18189", "只读隔离服务目录");
    let catalog = backend::catalog(&base)?;
    let mut mismatches = 0;
    let (mut files, mut graphs, mut extracted, mut compared, mut blocked) = (0, 0, 0, 0, 0);
    for item in std::fs::read_dir(dir)? {
        let path = item?.path();
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&path)?;
        files += 1;
        let original = prompt::compile(&doc, &catalog).ok();
        let plan = crate::switches::Plan::read(&doc)?;
        for sub in std::iter::once(None).chain((0..subgraphs(&doc).len()).map(Some)) {
            graphs += 1;
            let g = graph(&doc, sub);
            for (idx, n) in list(&g["nodes"]).iter().enumerate() {
                for (port, p) in list(&n["inputs"]).iter().enumerate() {
                    if !p["link"].is_null()
                        || !p["widget"].is_object()
                        || !matches!(
                            text(&p["type"]),
                            "INT" | "FLOAT" | "STRING" | "BOOLEAN" | "COMBO"
                        )
                    {
                        continue;
                    }
                    if plan.reported(sub, idx, n) == 4 {
                        blocked += 1;
                        continue;
                    }
                    let Ok((next, at)) = crate::primitive::extract(g, idx, port, &catalog) else {
                        blocked += 1;
                        continue;
                    };
                    let node = &next["nodes"][at];
                    assert!(meta(&next, node, &catalog).is_some());
                    extracted += 1;
                    if let Some(ref expected) = original {
                        let mut candidate = doc.clone();
                        *graph_mut(&mut candidate, sub) = next;
                        let compiled = prompt::compile(&candidate, &catalog);
                        if !compiled.as_ref().is_ok_and(|api| api == expected) {
                            mismatches += 1;
                            eprintln!(
                                "primitive_changed file={files} sub={sub:?} node={idx} port={port} mode={} compile_ok={}",
                                num(&n["mode"]),
                                compiled.is_ok()
                            );
                        }
                        compared += 1;
                    }
                }
            }
        }
    }
    ensure!(
        mismatches == 0,
        "提取参数不应改变执行图，共 {mismatches} 处异常"
    );
    println!(
        "primitive_local files={files} graphs={graphs} extracted={extracted} compared={compared} unsupported={blocked} submitted=0 files_written=0"
    );
    Ok(())
}

#[test]
fn primitive_example_and_combo_filter() -> Result<()> {
    let mut a = App::new(
        parse(include_str!("../../examples/primitive.json"))?,
        None,
        String::new(),
    );
    let doc = a.doc.clone();
    let mut value = doc["nodes"][6].clone();
    value["widgets_values"][0] = json!(640);
    a.apply_widgets(6, value, &[])?;
    for (idx, j) in [(0, 0), (1, 0), (2, 1)] {
        assert_eq!(a.doc["nodes"][idx]["widgets_values"][j], 640);
    }
    a.history(false);
    assert!(a.doc == doc);
    let mut a = App::new(
        parse(include_str!("../../examples/choices.json"))?,
        None,
        String::new(),
    );
    a.catalog = json!({"ImageScaleBy":{"input":{"required":{"image":["IMAGE"],"upscale_method":[["bilinear","area","bicubic"]],"scale_by":["FLOAT"]}}}});
    a.action(Action::ExtractParameter(6, 1))?;
    a.action(Action::StepChoice(7, 0, 1))?;
    assert_eq!(a.doc["nodes"][6]["widgets_values"][0], "area");
    a.doc["nodes"][7]["widgets_values"] = json!(["bicubic", "increment-wrap", "BI"]);
    assert!(prompt::advance_seeds(&mut a.doc, &a.catalog, None));
    assert_eq!(a.doc["nodes"][6]["widgets_values"][0], "bilinear");
    Ok(())
}

/// 旁路中的同类型输入同时承担透传候选的角色。拒绝写入且不能增加历史。
#[test]
fn primitive_bypass_untouched() -> Result<()> {
    let mut a = App::new(parse(crate::SAMPLE)?, None, String::new());
    a.doc["nodes"][0]["mode"] = json!(4);
    let before = a.doc.clone();
    assert!(a.action(Action::ExtractParameter(0, 0)).is_err());
    assert!(a.doc == before && a.undo.is_empty());
    Ok(())
}
