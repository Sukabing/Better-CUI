//! 旧式分线节点的原版对照和指针测试。只向对照脚本导出内置样例，
//! 用户工作流始终留在内存中，日志只输出数量和验证结论。
use super::*;

const DEMO: &str = include_str!("../../examples/reroutes.json");

fn connect_action(a: usize, b: usize, i: usize) -> Action {
    Action::Connect((Some(a), 0), (Some(b), i))
}

/// 每次接线都走桌面 action，保证隐式断开的下游与主操作共用一个历史项。
fn step(app: &mut App, action: Action) -> Result<()> {
    let before = app.doc.clone();
    let depth = app.undo.len();
    app.action(action)?;
    verify_links(app.g())?;
    crate::routes::Routes::read(app.g())?;
    assert_eq!(app.undo.len(), depth + 1);
    let after = app.doc.clone();
    app.history(false);
    assert_eq!(app.doc, before);
    app.history(true);
    assert_eq!(app.doc, after);
    Ok(())
}

#[test]
fn legacy_route_reference() -> Result<()> {
    let mut samples = vec![];
    let mut snap = |app: &App, tag: &str| {
        samples.push(json!({"tag":tag,"doc":app.g()}));
    };
    let mut app = App::new(parse(DEMO)?, None, String::new());
    snap(&app, "loaded");
    step(&mut app, Action::RouteType(6))?;
    snap(&app, "show");
    step(&mut app, Action::Detach(json!(6)))?;
    snap(&app, "detach");
    assert_eq!(app.g()["nodes"][6]["outputs"][0]["type"], "*");
    assert_eq!(app.g()["nodes"][6]["outputs"][0]["name"], "IMAGE");
    step(&mut app, connect_action(2, 6, 0))?;
    snap(&app, "mask");
    assert!(app.g()["nodes"][4]["inputs"][1]["link"].is_null());
    step(&mut app, Action::Detach(json!(1)))?;
    step(&mut app, connect_action(6, 3, 0))?;
    snap(&app, "branch");
    app.insert_from_search(legacy::create([536., 248.]), None)?;
    step(&mut app, Action::RouteType(7))?;
    step(&mut app, connect_action(6, 7, 0))?;
    snap(&app, "chain");
    step(&mut app, connect_action(0, 6, 0))?;
    snap(&app, "image");
    let retained = list(&app.g()["links"]).iter().find(|l| l[0] == 10).unwrap();
    assert_eq!(retained[5], "MASK");
    assert_eq!(legacy::chains(app.g())[0].label, "IMAGE");
    step(&mut app, connect_action(7, 4, 1))?;
    snap(&app, "image-out");
    step(&mut app, Action::Detach(json!(11)))?;
    snap(&app, "image-off");
    for j in [6usize, 7] {
        assert_eq!(app.g()["nodes"][j]["outputs"][0]["type"], "*");
        assert_eq!(app.g()["nodes"][j]["outputs"][0]["name"], "IMAGE");
    }
    // 对照脚本独立构造相同的原版内置节点。无模型权重，不排队。
    let string = json!({"input":{"required":{"value":["STRING",{}]}},"output":["STRING"]});
    app.insert_from_search(
        prompt::create("PrimitiveString", &string, [10., 620.]),
        None,
    )?;
    step(&mut app, connect_action(8, 6, 0))?;
    snap(&app, "string");
    let clip = json!({"input":{"required":{"clip":["CLIP",{}],"text":["STRING",{"multiline":true}]}},"output":["CONDITIONING"]});
    app.insert_from_search(prompt::create("CLIPTextEncode", &clip, [630., 680.]), None)?;
    step(&mut app, connect_action(7, 9, 1))?;
    snap(&app, "text");
    step(&mut app, Action::Detach(json!(13)))?;
    snap(&app, "text-off");
    for i in [6usize, 7] {
        let n = &app.g()["nodes"][i];
        assert_eq!(n["inputs"][0]["widget"]["name"], "value");
        assert_eq!(n["outputs"][0]["name"], "STRING");
        assert_eq!(n["size"], json!([90.4, 26]));
    }
    let mut app = App::new(parse(DEMO)?, None, String::new());
    step(&mut app, Action::RouteType(6))?;
    step(&mut app, Action::Detach(json!(6)))?;
    step(&mut app, Action::Detach(json!(7)))?;
    snap(&app, "empty");
    step(&mut app, connect_action(6, 4, 1))?;
    snap(&app, "end-image");
    step(&mut app, connect_action(6, 3, 0))?;
    snap(&app, "end-mix");
    assert!(app.g()["nodes"][4]["inputs"][1]["link"].is_null());
    assert_eq!(app.g()["nodes"][6]["outputs"][0]["name"], "MASK");
    if std::env::var("BETTER_CUI_LEGACY_EXPORT").as_deref() == Ok("1") {
        std::fs::write("target/legacyfix-cases.json", serde_json::to_vec(&samples)?)?;
    }
    println!(
        "legacy_route cases={} undo=match redo=match links=match submitted=0",
        samples.len()
    );
    Ok(())
}

#[test]
fn legacy_route_picker_and_pointer() -> Result<()> {
    let (ctx, mut app) = setup();
    app.event(&ctx, Event::Catalog(json!({})));
    let start = point(&app, 222., 15.);
    let end = point(&app, 360., 120.);
    picker_drop(&ctx, &mut app, start, end, "Reroute");
    find_shortcut(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    assert!(app.search.is_none());
    let node = &app.g()["nodes"][6];
    assert_eq!(node["type"], "Reroute");
    assert_eq!(node["outputs"][0]["type"], "IMAGE");
    assert_eq!(node["inputs"][0]["link"], 6);
    // 搜索回车只进入跟随阶段。先左击固定，再从胶囊两侧的真实插座拖线，
    // 避免把确认点击当成接线手势，或假设松线点总是新节点的输入圆心。
    assert!(app.placing_search());
    gesture(&ctx, &mut app, end, end);
    assert!(!app.placing_search());
    assert_eq!(app.undo.len(), 1);
    let layout = crate::canvas::Geometry::new(app.g(), &app.catalog, &[]);
    let input = layout.socket_position(6, false, 0).unwrap();
    let output = layout.socket_position(6, true, 0).unwrap();
    let (offset, z) = app.camera();
    let drag = |app: &mut App, from: Pos2, to: Pos2| {
        gesture(&ctx, app, from * z + offset, to * z + offset);
    };
    drag(&mut app, output, pos2(628., 177.));
    assert_eq!(app.g()["nodes"][4]["inputs"][1]["link"], 7);
    let before = app.doc.clone();
    drag(&mut app, pos2(222., 449.), input);
    assert!(app.g()["nodes"][4]["inputs"][1]["link"].is_null());
    assert_eq!(app.g()["nodes"][6]["outputs"][0]["type"], "MASK");
    verify_links(app.g())?;
    app.history(false);
    assert_eq!(app.doc, before);
    app.history(false);
    app.history(false);
    assert_eq!(app.doc, app.saved);
    Ok(())
}

#[test]
fn legacy_route_cycle_and_unrelated_edit() -> Result<()> {
    let mut doc = parse(DEMO)?;
    let other = insert(&mut doc, legacy::create([440., 320.]))?;
    let mut app = App::new(doc, None, String::new());
    step(&mut app, connect_action(6, other, 0))?;
    let before = app.doc.clone();
    assert!(app.action(connect_action(other, 6, 0)).is_err());
    assert_eq!(app.doc, before);
    assert_eq!(app.undo.len(), 1);
    app.edit()["nodes"][6]["size"] = json!([250, 26]);
    step(&mut app, Action::Detach(json!(1)))?;
    assert_eq!(app.g()["nodes"][6]["size"], json!([250, 26]));
    Ok(())
}

#[test]
fn legacy_route_local() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let mut nodes = 0;
    let mut existing = 0;
    let mut edges = 0;
    for entry in std::fs::read_dir(dir)? {
        let p = entry?.path();
        if p.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let doc = load(&p)?;
        for (i, n) in list(&doc["nodes"])
            .iter()
            .enumerate()
            .filter(|(_, n)| n["type"] == legacy::CLASS)
        {
            let id = &n["inputs"][0]["link"];
            if id.is_null() {
                continue;
            }
            let mut app = App::new(doc.clone(), None, String::new());
            let expected = n["outputs"][0]["type"].clone();
            let chain = legacy::chains(app.g())
                .into_iter()
                .find(|c| c.members.contains(&i))
                .context("分线链无效")?;
            ensure!(chain.label == expected, "旧版分线节点与来源类型不匹配");
            // 比较两种顺序。原始图断开后再在副本上校验，应等同于先在
            // 副本上重建反向引用再断开。历史操作必须恢复未修复的原文件。
            let (fixed, errors) = repair_outputs(&doc)?;
            let mut control = App::new(fixed, None, String::new());
            control.action(Action::Detach(id.clone()))?;
            verify_links(control.g())?;
            app.action(Action::Detach(id.clone()))?;
            let (checked, remaining) = repair_outputs(app.g())?;
            ensure!(
                errors == remaining && &checked == control.g(),
                "修改影响了额外的端口索引"
            );
            existing += usize::from(errors > 0);
            let now = &app.g()["nodes"][i];
            ensure!(now["outputs"][0]["type"] == "*", "断线后未恢复通配");
            ensure!(
                now["outputs"][0]["links"] == n["outputs"][0]["links"],
                "断线影响了下游"
            );
            app.history(false);
            ensure!(app.doc == doc, "旧版分线节点撤销不完整");
            nodes += 1;
            edges += list(&n["outputs"][0]["links"]).len();
        }
    }
    println!(
        "legacy_local nodes={nodes} outputs={edges} with_existing_index_errors={existing} upstream=match detach=match undo=match submitted=0"
    );
    Ok(())
}
