//! 用户图只在本地只读测试中读取。实际提交的图均由仓库示例或内存常量创建。
use super::*;
use egui::Context;

const DOC: &str = include_str!("../../examples/branches.json");
fn catalog() -> V {
    json!({
        "EmptyImage": {}, "SolidMask":{}, "FeatherMask":{}, "ImageCompositeMasked":{},
        "ImageFlip":{}, "ImageInvert":{},
        "MaskToImage":{"input":{"required":{"mask":["MASK"]}},"output":["IMAGE"]},
        "PreviewImage":{"output_node":true,"input":{"required":{"images":["IMAGE"]}}},
        "PreviewAny":{"output_node":true,"input":{"required":{"source":["*"]}}},
        "PreviewAudio":{"output_node":true,"input":{"required":{"audio":["AUDIO"]}}}
    })
}

#[test]
fn partial_prunes_missing_and_checks_dependencies() -> Result<()> {
    let mut doc = parse(DOC)?;
    let cat = catalog();
    let both = prompt::compile_outputs(&doc, &cat, &["6".into(), "9".into()])?;
    assert!(both == prompt::compile(&doc, &cat)?);
    doc["nodes"][7]["type"] = json!("NotInstalled");
    assert!(prompt::compile(&doc, &cat).is_err());
    let branch = prompt::compile_outputs(&doc, &cat, &["6".into()])?;
    assert_eq!(branch.as_object().unwrap().len(), 7);
    assert!(branch.get("8").is_none() && branch.get("9").is_none());
    for id in ["9", "7", "wrong", "5:6"] {
        assert!(prompt::compile_outputs(&doc, &cat, &[id.into()]).is_err());
    }
    assert!(prompt::compile_outputs(&doc, &cat, &[]).is_err());
    doc["nodes"][6]["mode"] = json!(4);
    let branch = prompt::compile_outputs(&doc, &cat, &["6".into()])?;
    assert_eq!(branch["6"]["inputs"]["images"], json!(["5", 0]));
    doc["nodes"][5]["mode"] = json!(2);
    assert!(prompt::compile_outputs(&doc, &cat, &["6".into()]).is_err());
    Ok(())
}

#[test]
fn partial_instance_paths_and_scoped_seeds() -> Result<()> {
    let mut doc = json!({"nodes":[{"id":1,"type":"box"},{"id":2,"type":"box"},
        {"id":3,"type":"K","widgets_values":[14,"increment"]}],
        "definitions":{"subgraphs":[{"id":"box","nodes":[
            {"id":3,"type":"K","widgets_values":[99,"increment"]},
            {"id":4,"type":"PreviewAny","inputs":[{"name":"source","link":1}]}
        ],"links":[[1,3,0,4,0,"INT"]]}]}});
    let mut cat = catalog();
    cat["K"] = json!({"input":{"required":{"seed":["INT",{"min":0,"max":100}]}}});
    let api = prompt::compile_outputs(&doc, &cat, &["2:4".into()])?;
    assert_eq!(api["2:4"]["inputs"]["source"], json!(["2:3", 0]));
    assert!(api.get("1:3").is_none() && api.get("3").is_none());
    let ids = api.as_object().unwrap().keys().cloned().collect();
    assert!(prompt::advance_seeds(&mut doc, &cat, Some(&ids)));
    assert_eq!(subgraphs(&doc)[0]["nodes"][0]["widgets_values"][0], 100);
    assert_eq!(doc["nodes"][2]["widgets_values"][0], 14);
    doc["nodes"][1]["mode"] = json!(4);
    assert!(prompt::compile_outputs(&doc, &cat, &["2:4".into()]).is_err());
    Ok(())
}

#[test]
fn partial_preview_is_atomic() -> Result<()> {
    let doc = parse(DOC)?;
    let mut a = App::new(doc.clone(), None, String::new());
    a.catalog = catalog();
    a.catalog.as_object_mut().unwrap().remove("PreviewImage");
    assert!(a.action(Action::AddPreview(2, 0)).is_err());
    assert!(a.doc == doc && a.undo.is_empty());
    a.catalog = catalog();
    assert!(a.action(Action::RunSelected).is_err());
    for (source, extra) in [(2, 2), (0, 1)] {
        a.action(Action::AddPreview(source, 0))?;
        assert_eq!(list(&a.doc["nodes"]).len(), 9 + extra);
        verify_links(&a.doc)?;
        let target = &a.doc["nodes"][a.canvas.selected[0]];
        assert_eq!(target["type"], "PreviewImage");
        let api = prompt::compile_outputs(&a.doc, &a.catalog, &[key(&target["id"])])?;
        assert_eq!(api.as_object().unwrap().len(), extra + 1);
        for n in &list(&a.doc["nodes"])[..9] {
            assert!(!crate::canvas::bounds(target).intersects(crate::canvas::bounds(n)));
        }
        a.history(false);
        assert!(a.doc == doc);
    }
    Ok(())
}

#[test]
fn partial_adapted_ports_keep_sources() -> Result<()> {
    let doc = json!({"nodes":[{"id":1,"type":"Text"},
        {"id":2,"type":"TagCombiner","inputs":[{"name":"texts.text_0","link":1}]},
        {"id":3,"type":"PreviewAny","inputs":[{"name":"source","link":2}]}],
        "links":[[1,1,0,2,0,"STRING"],[2,2,0,3,0,"STRING"]]});
    let mut cat = catalog();
    cat["Text"] = json!({});
    cat["TagCombiner"] = json!({"input":{"optional":{"only_unique_diff":["BOOLEAN"],
        "text_1":["STRING"],"text_2":["STRING"],"text_3":["STRING"],"text_4":["STRING"]}}});
    let part = prompt::compile_outputs(&doc, &cat, &["3".into()])?;
    assert_eq!(part["2"]["inputs"]["text_1"], json!(["1", 0]));
    assert!(part == prompt::compile(&doc, &cat)?);
    Ok(())
}

#[test]
fn partial_preserves_other_results() {
    let mut g = crate::gallery::Gallery::default();
    let ctx = Context::default();
    for k in ["6", "9"] {
        g.text.insert(k.into(), k.into());
        g.insert(
            &ctx,
            k.into(),
            egui::ColorImage::filled([4, 4], C::WHITE),
            None,
            false,
        );
    }
    g.text_open = Some("9".into());
    g.begin_branch(&["6".to_owned()].into());
    assert!(g.text.contains_key("9") && g.nodes.contains_key("9"));
    assert!(!g.text.contains_key("6") && !g.nodes.contains_key("6"));
    assert_eq!(g.text_open.as_deref(), Some("9"));
}

fn isolated() -> Result<String> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base == "http://127.0.0.1:18189", "仅使用隔离后端");
    Ok(base)
}

/// 核对后端实际执行列表、收到的图片和保留的完整历史画布，避免仅测导出的 JSON。
fn queue(a: &mut App) -> Result<Vec<V>> {
    a.action(Action::RunSelected)?;
    receive_history(a)
}

fn receive_history(a: &mut App) -> Result<Vec<V>> {
    let ctx = Context::default();
    let mut ids = vec![];
    while a.working() {
        let e = a.rx.recv_timeout(Duration::from_secs(30))?;
        if let Event::Run(_, ref event) = e {
            match event.as_ref() {
                Event::Queued(id) => ids.push(id.clone()),
                Event::Error(msg) => anyhow::bail!("{msg}"),
                _ => {}
            }
        }
        a.event(&ctx, e);
    }
    assert_eq!(ids.len(), a.repeats);
    assert!(a.branches.is_empty());
    ids.into_iter()
        .map(|id| {
            let h = backend::get(&backend::http(), &format!("{}/history/{id}", a.base))?;
            Ok(h[&id].clone())
        })
        .collect()
}

/// 一次普通运行和一次局部重跑。仅使用仓库内置整数样例，逐项核对
/// 两个文本框和回执，局部重跑必须保留另一个分支上次的列表结果。
#[test]
#[ignore = "只在隔离后端执行无模型的循环累加样例"]
fn loop_ports_native_history_and_partial() -> Result<()> {
    let doc = parse(include_str!("../../examples/loop-sums.json"))?;
    verify_links(&doc)?;
    let mut a = App::new(doc.clone(), None, isolated()?);
    a.catalog = backend::catalog(&a.base)?;
    // 手势辅助函数会消费并丢弃纹理增量。它不能与后面的 CPU 渲染器
    // 共用 egui 上下文，否则第一次绘制会缺少整个字体图集。
    let ctx = Context::default();
    for _ in 0..3 {
        super::tests::tick(&ctx, &mut a, vec![]);
    }
    let button = super::tests::text_control(&ctx, &mut a, "运行", 0.);
    super::tests::gesture(&ctx, &mut a, button, button);
    ensure!(a.working(), "未从运行按钮启动");
    let all = receive_history(&mut a)?;
    assert_eq!(all[0]["outputs"]["8"]["text"], json!(["2", "5", "8"]));
    assert_eq!(all[0]["outputs"]["7"]["text"], json!(["2", "7", "15"]));
    assert_eq!(a.gallery.text["8"], "2\n5\n8");
    assert_eq!(a.gallery.text["7"], "2\n7\n15");
    let path = std::env::var_os("BETTER_CUI_LOOP_RENDER").map(PathBuf::from);
    if let Some(p) = &path {
        ensure!(
            !p.exists() && p.extension().is_some_and(|e| e == "png"),
            "截图需要新的 PNG 路径"
        );
    }
    let mut cpu = crate::native::Cpu::new();
    a.invalidate();
    cpu.snapshot(&mut a, path.as_deref())?;
    let rendered = cpu.test_pixels().to_vec();
    ensure!(
        rendered
            .iter()
            .filter(|p| p[0] > 180 && p[1] > 180 && p[2] > 180)
            .count()
            > 500,
        "离屏截图缺少正文或端口"
    );
    // 核对两份文本确实被画到帧缓冲，单独清空时必须各有像素差异。
    for id in ["7", "8"] {
        let content = a.gallery.text.remove(id).unwrap();
        cpu.snapshot(&mut a, None)?;
        ensure!(
            rendered != cpu.test_pixels(),
            "缺少循环结果 #{id} 的画布预览"
        );
        a.gallery.text.insert(id.into(), content);
    }
    let output = list(&a.doc["nodes"])
        .iter()
        .position(|n| n["id"] == 7)
        .context("缺少累加预览")?;
    a.canvas.selected = vec![output];
    let partial = queue(&mut a)?;
    assert_eq!(partial[0]["prompt"][4], json!(["7"]));
    assert_eq!(partial[0]["outputs"]["7"]["text"], json!(["2", "7", "15"]));
    assert_eq!(a.gallery.text["8"], "2\n5\n8");
    assert_eq!(a.gallery.text["7"], "2\n7\n15");
    assert_eq!(a.doc, doc);
    println!("loop_native full=2,5,8/2,7,15 partial=2,7,15 retained=2,5,8 document=unchanged");
    Ok(())
}

#[test]
#[ignore = "只向隔离后端提交合成分支，先缺插件再恢复两路"]
fn partial_checked_queue() -> Result<()> {
    let mut a = App::new(parse(DOC)?, None, isolated()?);
    a.catalog = backend::catalog(&a.base)?;
    for (source, expected) in [
        ("UninstalledFixture", json!(["6"])),
        ("ImageFlip", json!(["6", "9"])),
    ] {
        a.edit()["nodes"][7]["type"] = json!(source);
        a.check_branches()?;
        // 从真实窗口的勾选与运行按钮进入。检查结果与后端历史都要符合预期。
        let ctx = Context::default();
        super::output_tests::click(&ctx, &mut a, "全选可编译项");
        assert!(!a.working());
        let button = format!("运行 {} 项", expected.as_array().unwrap().len());
        super::output_tests::click(&ctx, &mut a, &button);
        assert!(a.branch_check.is_none() && a.working());
        let history = receive_history(&mut a)?;
        assert_eq!(history.len(), 1);
        let result = &history[0];
        // ComfyUI 历史中的目标由集合生成，顺序跨进程不稳定。比较全部 ID
        // 和数量，仍会发现重复目标或意外执行了未勾选的分支。
        let mut actual: Vec<_> = list(&result["prompt"][4]).iter().map(text).collect();
        actual.sort_unstable();
        assert_eq!(json!(actual), expected);
        assert!(actual.iter().all(|&id| result["outputs"][id].is_object()));
        println!("branch_check_queue targets={actual:?} outputs=match");
        assert!(result["prompt"][2].get("8").is_some() == (source == "ImageFlip"));
        assert_eq!(
            result["outputs"].as_object().unwrap().len(),
            expected.as_array().unwrap().len()
        );
    }
    Ok(())
}

#[test]
#[ignore = "需要项目隔离后端，提交双输出示例及纯合成文本"]
fn partial_real_queue() -> Result<()> {
    let base = isolated()?;
    let mut a = App::new(parse(DOC)?, None, base.clone());
    // 后端会检查所有提交节点的类型。无关分支未安装时，第一路仍能入队。
    a.doc["nodes"][7]["type"] = json!("UninstalledFixture");
    a.canvas.selected = vec![5];
    a.repeats = 2;
    for entry in queue(&mut a)? {
        assert_eq!(entry["prompt"][4], json!(["6"]));
        assert_eq!(entry["prompt"][2].as_object().unwrap().len(), 7);
        assert!(entry["prompt"][3]["extra_pnginfo"]["workflow"] == a.doc);
        assert!(entry["outputs"].get("9").is_none());
    }
    let old = a.gallery.nodes["6"][0].original.clone().unwrap();
    a.doc["nodes"][7]["type"] = json!("ImageFlip");
    a.canvas.selected = vec![8];
    a.repeats = 1;
    let history = queue(&mut a)?;
    assert_eq!(history[0]["prompt"][4], json!(["9"]));
    assert!(std::sync::Arc::ptr_eq(
        &old,
        a.gallery.nodes["6"][0].original.as_ref().unwrap()
    ));
    let read = |id: &str| -> Result<egui::ColorImage> {
        let file = a.gallery.nodes[id][0].original.as_ref().unwrap();
        backend::decode(&std::fs::read(&file.path)?)
    };
    assert!(read("6")?.pixels() != read("9")?.pixels());
    a.canvas.selected = vec![5, 8];
    let history = queue(&mut a)?;
    assert_eq!(history[0]["outputs"].as_object().unwrap().len(), 2);
    for id in ["6", "9"] {
        assert!(history[0]["outputs"][id].is_object());
    }
    a.action(Action::AddPreview(3, 0))?;
    let entry = queue(&mut a)?;
    assert_eq!(entry[0]["prompt"][4], json!(["11"]));
    assert!(a.gallery.nodes.contains_key("11"));
    let mut txt = App::new(super::empty_workflow(), None, base);
    txt.catalog = a.catalog;
    let mut n = prompt::create(
        "PrimitiveStringMultiline",
        &txt.catalog["PrimitiveStringMultiline"],
        [0., 0.],
    );
    n["widgets_values"][0] = json!("分支预览测试");
    insert(&mut txt.doc, n)?;
    txt.action(Action::AddPreview(0, 0))?;
    // 模拟此前同编号的图片已被打开，另一路图片仍然可用。让真实的文本
    // 事件经过任务编号、分支清理和查看器绘制，避免只检查图库方法而漏掉事件顺序。
    let ctx = Context::default();
    for id in ["9", "2"] {
        txt.gallery.insert(
            &ctx,
            id.into(),
            egui::ColorImage::filled([16, 12], C::BLUE),
            None,
            false,
        );
    }
    txt.gallery.open("2", 0);
    queue(&mut txt)?;
    assert_eq!(txt.gallery.text["2"], "分支预览测试");
    assert!(!txt.gallery.nodes.contains_key("2"));
    txt.gallery.latest();
    super::tests::tick(&ctx, &mut txt, vec![]);
    assert_eq!(txt.gallery.test_opened(), Some(("9", 0)));
    println!("partial_text_viewer old=2 retained=9 reopened=9");
    println!("partial_queue selected=6,6,9,both,11,text other_result=retained history=full");
    Ok(())
}

#[test]
#[ignore = "只编译本机文件，绝不提交工作流，输出仅含数量"]
fn partial_local_audit() -> Result<()> {
    let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let cat = backend::catalog(&isolated()?)?;
    let (mut files, mut full, mut rescued, mut outputs, mut ok, mut preview) = (0, 0, 0, 0, 0, 0);
    let (mut groups, mut multi, mut rescued_multiple) = (0, 0, 0);
    let (mut nested, mut with_nested) = (0, 0);
    let mut inspector = App::new(super::empty_workflow(), None, String::new());
    inspector.catalog = cat.clone();
    for entry in std::fs::read_dir(folder)? {
        let p = entry?.path();
        if !p
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&p)?;
        files += 1;
        let entire = prompt::compile(&doc, &cat);
        let complete = entire.is_ok();
        full += usize::from(complete);
        let mut valid = 0;
        for n in list(&doc["nodes"]) {
            if cat[text(&n["type"])]["output_node"] != true
                || matches!(n["mode"].as_i64(), Some(2 | 4))
            {
                continue;
            }
            outputs += 1;
            if let Ok(api) = prompt::compile_outputs(&doc, &cat, &[key(&n["id"])]) {
                // 文件名前缀可含当前时间。比较同一节点的接线，忽略两次调用的时间差。
                if let Ok(full_api) = &entire {
                    for (id, node) in api.as_object().unwrap() {
                        assert!(node["class_type"] == full_api[id]["class_type"]);
                        for (k, v) in node["inputs"].as_object().unwrap() {
                            if let [src, slot] = list(v)
                                && src.is_string()
                                && slot.is_number()
                            {
                                assert!(
                                    full_api[id]["inputs"][k] == *v && api.get(text(src)).is_some()
                                );
                            }
                        }
                    }
                }
                valid += 1;
            }
        }
        // 对照独立逐路编译与窗口的组合选择。只统计数量，绝不发送用户的执行图。
        inspector.doc = doc.clone();
        inspector.invalidate();
        inspector.check_branches()?;
        let mut dialog = inspector.branch_check.take().unwrap();
        let all = if dialog.ready() == 0 {
            ensure!(
                dialog.checked_group(&inspector).is_err(),
                "空选择不应生成目标"
            );
            Vec::new()
        } else {
            // 不能把组合编译失败误计为「没有子图输出」。
            dialog.checked_group(&inspector)?
        };
        let children = all.iter().filter(|id| id.contains(':')).count();
        nested += children;
        with_nested += usize::from(children > 0);
        // 可整图编译的文件以展开后的 API 为独立基准，包含共享定义的每个实际实例。
        if let Ok(api) = &entire {
            let expected: std::collections::BTreeSet<_> = api
                .as_object()
                .unwrap()
                .iter()
                .filter(|(_, n)| cat[text(&n["class_type"])]["output_node"] == true)
                .map(|(id, _)| id)
                .collect();
            ensure!(
                expected == all.iter().collect(),
                "跨实例输出集合与完整执行图不一致"
            );
        }
        dialog.include_nested(false);
        let selected = dialog.checked_group(&inspector);
        if valid == 0 {
            assert!(selected.is_err());
        } else {
            let selected = selected?;
            assert_eq!(selected.len(), valid);
            groups += 1;
            multi += usize::from(valid > 1);
            rescued_multiple += usize::from(!complete && valid > 1);
        }
        assert!(inspector.doc == doc && !inspector.working() && inspector.undo.is_empty());
        ok += valid;
        rescued += usize::from(!complete && valid > 0);
        if !complete
            && let Some(index) = list(&doc["nodes"])
                .iter()
                .position(|n| n["type"] == "CR Text Input Switch")
        {
            let mut a = App::new(doc.clone(), None, String::new());
            a.catalog = cat.clone();
            a.add_preview(index, 0)?;
            verify_links(&a.doc)?;
            if prompt::compile(&a.doc, &cat).is_ok() {
                preview += 1
            }
            a.history(false);
            assert!(a.doc == doc);
        }
        assert!(load(&p)? == doc);
    }
    println!(
        "branch_nested files={files} with_nested={with_nested} nested_compilable={nested} submitted=0"
    );
    println!(
        "branch_groups files={files} compiled={groups} multiple={multi} partial_multiple={rescued_multiple} submitted=0"
    );
    println!(
        "partial_local files={files} full={full} root_outputs={outputs} compilable={ok} additional_files={rescued} preview_copy={preview} submitted=0"
    );
    Ok(())
}

/// 根画布没有普通输出。用鼠标在两个不同实例各选一条分支，核对
/// 后端实际目标、被删去的另两条分支以及历史中未被裁剪的工作流。
#[test]
#[ignore = "仅在隔离 CPU 服务运行内置双实例样例"]
fn partial_check_cross_instance_queue() -> Result<()> {
    let doc = parse(include_str!("../../examples/instances.json"))?;
    let mut a = App::new(doc.clone(), None, isolated()?);
    a.catalog = backend::catalog(&a.base)?;
    let ctx = Context::default();
    a.check_branches()?;
    for label in ["#10:6 ·", "#11:9 ·"] {
        super::output_tests::click(&ctx, &mut a, label);
    }
    assert!(!a.working() && a.sub.is_none());
    super::output_tests::click(&ctx, &mut a, "运行 2 项");
    assert!(a.working() && a.branch_check.is_none());
    let h = receive_history(&mut a)?;
    let record = &h[0];
    let mut ids: Vec<_> = list(&record["prompt"][4]).iter().map(text).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["10:6", "11:9"]);
    let api = &record["prompt"][2];
    for (leaf, parent, input) in [("10:6", "10:7", "5"), ("11:9", "11:8", "1")] {
        assert_eq!(api[leaf]["inputs"]["images"], json!([parent, 0]));
        assert_eq!(api[parent]["inputs"]["image"], json!([input, 0]));
        assert_eq!(a.gallery.nodes[leaf].len(), 1);
        assert!(record["outputs"][leaf].is_object());
    }
    assert_eq!(record["outputs"].as_object().unwrap().len(), 2);
    for id in ["10:8", "10:9", "11:6", "11:7"] {
        assert!(api.get(id).is_none() && !a.gallery.nodes.contains_key(id));
    }
    assert!(record["prompt"][3]["extra_pnginfo"]["workflow"] == doc);
    assert!(a.doc == doc && a.undo.is_empty() && a.sub.is_none());
    println!(
        "branch_cross_instance targets=10:6,11:9 upstream=5,1 other_paths=pruned previews=2 history=complete"
    );
    Ok(())
}

/// 在同一子图定义的两个实例上分别只运行一个输出。通过后端历史验证
/// 真实目标与执行节点，不能让两个实例共享同一份缩略图或错误提交整张图。
#[test]
#[ignore = "只在项目的隔离服务运行示例"]
fn instance_branch_queue() -> Result<()> {
    let doc = parse(include_str!("../../examples/instances.json"))?;
    let mut app = App::new(doc.clone(), None, isolated()?);
    let ctx = Context::default();
    app.catalog = backend::catalog(&app.base)?;
    let def = &subgraphs(&doc)[0]["id"];
    let mut previous = None;
    let mut view = App::instance_example()?;
    let mut cpu = crate::native::Cpu::new();
    for path in ["10", "11"] {
        app.enter_instance(&ctx, path, def)?;
        let id = format!("{path}:6");
        app.canvas.selected = vec![0];
        let history = queue(&mut app)?;
        let result = &history[0];
        assert_eq!(result["prompt"][4], json!([id]));
        assert_eq!(
            result["prompt"][2][&id]["inputs"]["images"],
            json!([format!("{path}:7"), 0])
        );
        assert_eq!(
            result["prompt"][2][format!("{path}:7")]["inputs"]["image"],
            json!([if path == "10" { "5" } else { "1" }, 0])
        );
        assert!(result["prompt"][3]["extra_pnginfo"]["workflow"] == doc);
        let p = &app.gallery.nodes[&id][0].original.as_ref().unwrap().path;
        let pixels = image::load_from_memory(&std::fs::read(p)?)?.to_rgb8();
        assert_eq!(pixels.dimensions(), (768, 512));
        if let Some(before) = previous {
            ensure!(pixels != before, "不同实例错误复用预览");
        }
        // 接收任务的测试 Context 与真正光栅器分开，重新上传到 CPU 的纹理表，
        // 不能跨 Context 复用纹理编号。测试只读取合成输出。
        view.event(
            &cpu.ctx,
            Event::Live(
                id,
                egui::ColorImage::from_rgb([768, 512], pixels.as_raw()).into(),
                false,
            ),
        );
        previous = Some(pixels);
    }
    cpu.menu_snapshot(&mut view, "target/instance-results.png")?;
    ensure!(
        app.gallery.nodes.contains_key("10:6") && app.gallery.nodes.contains_key("11:6"),
        "另一实例的预览丢失"
    );
    println!("instance_branch targets=10:6,11:6 upstream=5,1 pixels=distinct cached=2");
    Ok(())
}

/// 空布局经过核心节点时不附加边界框。这样可以直接比较预览文本与后端
/// 执行参数，并单独验证历史画布仍保留模板。无模型，仅读写项目隔离队列。
#[test]
#[ignore = "在隔离 ComfyUI 执行动态提示词合成示例"]
fn dynamic_prompt_queue() -> Result<()> {
    let doc = parse(include_str!("../../examples/dynamic-prompts.json"))?;
    let mut a = App::new(doc.clone(), None, isolated()?);
    a.catalog = backend::catalog(&a.base)?;
    ensure!(
        a.catalog["TextToList"]["python_module"] == "custom_nodes.better_cui_fixture",
        "缺少项目测试标记"
    );
    a.repeats = 4;
    let mut distinct = std::collections::HashSet::new();
    for partial in [false, true] {
        let entries = if partial {
            a.canvas.selected = vec![2];
            queue(&mut a)?
        } else {
            a.start(true);
            receive_history(&mut a)?
        };
        for entry in entries {
            let compiled = &entry["prompt"][2];
            let s = text(&compiled["2"]["inputs"]["prompt"]);
            assert!(
                s.starts_with("一座")
                    && s.contains("灯塔。\n")
                    && s.ends_with("，海鸥飞过。")
                    && !s.contains(['{', '}', '|', '/'])
            );
            assert_eq!(entry["outputs"]["3"]["text"][0], s);
            assert!(entry["prompt"][3]["extra_pnginfo"]["workflow"] == doc);
            // 服务校验输入时会拆掉 __value__，历史记录提供的是已解包数组。
            // 发送前的包裹结构单独用原版 graphToPrompt 对照。
            assert_eq!(compiled["1"]["inputs"]["editor_state"], json!([]));
            distinct.insert(s.to_owned());
        }
        assert!(a.doc == doc && a.saved == doc);
        assert!(
            a.gallery
                .text
                .get("3")
                .is_some_and(|s| distinct.contains(s))
        );
    }
    println!(
        "dynamic_queue full=4 partial=4 distinct={} preview=match history=template changed=false",
        distinct.len()
    );
    Ok(())
}

/// 真正执行核心 CreateBoundingBoxes 和布局节点。对照前端的像素坐标、
/// 后端千分比边界、文本和顺序，防止只有数组序列化正确而框实际为空。
#[test]
#[ignore = "只向隔离服务提交无模型边界框示例"]
fn box_layout_queue() -> Result<()> {
    let doc = parse(include_str!("../../examples/boxes.json"))?;
    let mut a = App::new(doc, None, isolated()?);
    a.catalog = backend::catalog(&a.base)?;
    ensure!(
        a.catalog["TextToList"]["python_module"] == "custom_nodes.better_cui_fixture",
        "缺少隔离标记"
    );
    for edited in [false, true] {
        if edited {
            let r = egui::Rect::from_min_size(Pos2::ZERO, vec2(1024., 768.));
            let h = crate::boxes::Hold::begin(
                0,
                &a.doc["nodes"][0],
                r,
                egui::pos2(160., 200.),
                None,
                false,
            )
            .unwrap();
            a.action(Action::BoxDrag(h, egui::pos2(224., 104.), true))?;
        }
        let expected = a.doc.clone();
        a.start(true);
        let entry = receive_history(&mut a)?.remove(0);
        assert!(entry["prompt"][3]["extra_pnginfo"]["workflow"] == expected);
        let result = text(&entry["outputs"]["3"]["text"][0]);
        let json = result
            .strip_prefix(text(&expected["nodes"][1]["widgets_values"][0]))
            .context("缺少布局前缀")?;
        let rows: V = serde_json::from_str(json)?;
        assert_eq!(list(&rows).len(), 3);
        assert_eq!(
            rows[0]["bbox"],
            if edited {
                json!([42, 156, 667, 469])
            } else {
                json!([167, 94, 792, 406])
            }
        );
        assert_eq!(rows[1]["bbox"], json!([625, 531, 833, 906]));
        assert_eq!(rows[2]["bbox"], json!([125, 531, 292, 875]));
        assert_eq!(rows[2]["desc"], "海报标题 \"海风来信\"");
        assert!(a.doc == expected && a.gallery.text["3"] == result);
        println!(
            "box_queue edited={edited} regions=3 bounds=match text=match preview=match history=match"
        );
    }
    Ok(())
}

// 仅向隔离服务提交。一次全图、一次选中分支、一次新输入，
// 最后从首个历史结果恢复，确保读历史不会再提交生成任务。
#[test]
#[ignore = "固定隔离服务，三次无模型提交"]
fn box_source_queue() -> Result<()> {
    let doc = parse(include_str!("../../examples/boxes-input.json"))?;
    let mut a = App::new(doc.clone(), None, isolated()?);
    a.catalog = backend::catalog(&a.base)?;
    ensure!(
        a.catalog["TextToList"]["python_module"] == "custom_nodes.better_cui_fixture",
        "缺少隔离标记"
    );
    let mut first = V::Null;
    for (i, (x, bbox)) in [
        (64, [188, 83, 875, 375]),
        (96, [250, 125, 938, 417]),
        (192, [188, 250, 875, 542]),
    ]
    .into_iter()
    .enumerate()
    {
        if i == 1 {
            let frame = egui::Rect::from_min_size(Pos2::ZERO, vec2(768., 512.));
            let h = crate::boxes::Hold::begin(
                5,
                &a.doc["nodes"][5],
                frame,
                egui::pos2(128., 160.),
                None,
                false,
            )
            .unwrap();
            a.action(Action::BoxDrag(h, egui::pos2(160., 192.), true))?;
            assert_eq!(a.doc["nodes"][5]["widgets_values"][2][0]["x"], 96);
            a.canvas.selected = vec![8];
        }
        if i == 2 {
            let n = &mut a.edit()["nodes"][6];
            let mut boxes: V = serde_json::from_str(text(&n["widgets_values"][0]))?;
            boxes[0]["x"] = json!(192);
            n["widgets_values"][0] = json!(boxes.to_string());
            n["widgets_values_named"]["value"] = n["widgets_values"][0].clone();
        }
        let sent = a.doc.clone();
        let entry = if i == 1 {
            queue(&mut a)?
        } else {
            a.start(true);
            receive_history(&mut a)?
        }
        .remove(0);
        assert!(entry["prompt"][3]["extra_pnginfo"]["workflow"] == sent);
        if i == 0 {
            first = entry.clone();
        }
        let n = &a.doc["nodes"][5];
        let v = &n["widgets_values"];
        assert_eq!(list(&v[2]).len(), 3);
        assert_eq!(v[2][0]["x"], x);
        assert_eq!(v[3], entry["outputs"]["6"]["input_bboxes"]);
        assert_eq!(v[2], n["widgets_values_named"]["editor_state"]);
        assert_eq!(v[3], n["widgets_values_named"]["last_incoming"]);
        assert!(a.gallery.box_sources.texture(Some("6"), n).is_some());
        assert!(!a.gallery.nodes.contains_key("6") && a.gallery.nodes.contains_key("10"));
        let result = text(&entry["outputs"]["9"]["text"][0]);
        let rows: V = serde_json::from_str(
            result
                .strip_prefix(text(&sent["nodes"][7]["widgets_values"][0]))
                .context("缺少前缀")?,
        )?;
        assert_eq!(rows[0]["bbox"], json!(bbox));
        assert_eq!(a.gallery.text["9"], result);
        if i == 1 {
            assert!(sent == a.doc && entry["outputs"]["10"].is_null());
        }
        if i == 2 {
            a.history(false);
            assert!(a.doc == sent);
        }
        println!(
            "box_source run={} x={x} bbox={bbox:?} history=match named=match reference=separate",
            i + 1
        );
    }
    let ctx = Context::default();
    a.busy = true;
    a.event(&ctx, Event::History(doc, first, Default::default()));
    while a.working() {
        let e = a.rx.recv_timeout(Duration::from_secs(30))?;
        a.event(&ctx, e);
    }
    let n = &a.doc["nodes"][5];
    assert_eq!(n["widgets_values"][2][0]["x"], 64);
    assert!(a.gallery.box_sources.texture(Some("6"), n).is_some());
    a.gallery.clear_media();
    assert!(a.gallery.box_sources.texture(Some("6"), n).is_none());
    println!("box_source history_restore=match clear_media=released undo=match");
    Ok(())
}
