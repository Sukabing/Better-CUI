//! 独立拼接工作流必须与原来图中的推理节点彻底断开。
use super::*;
use crate::app::tests::{gesture, text_control, tick};

fn catalog() -> V {
    let mut controls: V = serde_json::from_str(include_str!("../../saved_widgets.json")).unwrap();
    json!({(MANIFEST):{"category":CATEGORY, "output_node":true,
        "output":["STRING","STRING"],"output_name":["report","output_path"],
        "input":{"required":controls[MANIFEST].take(),"optional":{"after":["*",{"forceInput":true}]}}}})
}

#[test]
fn segments_history_keeps_completed_output_only() -> Result<()> {
    let history = json!({
        "old":{"status":{"status_str":"success","completed":true},"outputs":{
            "1":{"images":[{"filename":"first.mp4","type":"output"},{"filename":"cover.png","type":"output"}]}}},
        "bad":{"status":{"status_str":"error","completed":true},"outputs":{
            "2":{"videos":[{"filename":"bad.mp4","type":"output"}]}}},
        "new":{"status":{"status_str":"success","completed":true},"outputs":{
            "3":{"gifs":[{"filename":"final.MP4","type":"output","subfolder":"剪辑\\第二场"},
                {"filename":"final.MP4","type":"output","subfolder":"剪辑/第二场"},
                {"filename":"preview.mp4","type":"temp"},{"filename":"input.mp4","type":"input"},
                {"filename":"test.mp4","type":"output","subfolder":".."},
                {"filename":"c:/secret.mp4","type":"output"},{"filename":"ref.mp4","subfolder":42,"type":"output"}]}}}
    });
    assert_eq!(
        candidates(&history)?,
        ["剪辑/第二场/final.MP4", "first.mp4"]
    );
    Ok(())
}

#[test]
fn segments_path_validation_and_atomic_append() -> Result<()> {
    let mut d = Dialog::default();
    d.append("two.mp4\r\nx\\one.mp4\ntwo.mp4")?;
    assert_eq!(d.paths, ["two.mp4", "x/one.mp4", "two.mp4"]);
    let saved = d.paths.clone();
    for bad in [
        "",
        "/folder.mp4",
        r"C:\clips\a.mp4",
        "one.mp4\n../escape.mp4",
        "a//b.mp4",
        "https://site/test.mp4",
        "NUL.mp4",
        "test.mp4:other.mp4",
        "file.mp4 ",
        "Bad\0Name.mp4",
        "a/./b.mp4",
        "s../b.mp4",
        "path/COM2.mp4",
    ] {
        assert!(d.append(bad).is_err());
        assert_eq!(d.paths, saved);
    }
    assert!(d.append(&"file.mp4\n".repeat(LIMIT)).is_err());
    assert!(d.append(&format!("{}.mp4", "片".repeat(100000))).is_err());
    assert_eq!(d.paths, saved);
    Ok(())
}

#[test]
fn segments_no_director_submit_without_manifest() -> Result<()> {
    let mut api = json!({
        "1":{"class_type":"ComfyMiniMaxH3Director","inputs":{}},
        "2":{"class_type":MANIFEST,"inputs":{"after":["1",5],"manifest_path":"","manifest_json":""}}
    });
    let cat = catalog();
    assert!(before_submit(&api, &cat).is_err());
    before_submit(&api, &json!({}))?;
    for mode in ["segments", "segment", "per_segment", "BY_SEGMENT"] {
        api["1"]["inputs"]["timeline_data"] =
            json!(json!({"output":{"export_mode":mode}}).to_string());
        before_submit(&api, &cat)?;
    }
    api["1"]["inputs"]["timeline_data"] = json!(r#"{"output":{"exportMode":"all"}}"#);
    assert!(before_submit(&api, &cat).is_err());
    api["1"]["inputs"]["timeline_data"] =
        json!(r#"{"output":{"exportMode":"segments"},"runSelectEnabled":true}"#);
    assert!(before_submit(&api, &cat).is_err());
    api["2"]["inputs"]["manifest_path"] = json!("list.json");
    before_submit(&api, &cat)?;
    api["2"]["inputs"]["manifest_json"] = json!(r#"{"segments":["a.mp4"]}"#);
    assert!(before_submit(&api, &cat).is_err());
    api["2"]["inputs"]["manifest_json"] = json!("");
    api["2"]["inputs"]["manifest_path"] = json!("");
    api["1"]["class_type"] = json!("VHS_VideoCombine");
    api["2"]["inputs"]["after"] = json!(["1", 0]);
    before_submit(&api, &cat)?;
    api["2"]["inputs"]["after"] = V::Null;
    assert!(before_submit(&api, &cat).is_err());
    api.as_object_mut().unwrap().remove("2");
    before_submit(&api, &cat)
}

/// 这些错误必须在导演推理前终止。给出合法清单时，after 可接任意依赖端口。
#[test]
fn segments_validate_static_inputs_before_inference() -> Result<()> {
    let cat = catalog();
    let mut api = json!({
        "1":{"class_type":crate::director::CLASS,"inputs":{}},
        "2":{"class_type":MANIFEST,"inputs":{"after":["1",0]}}
    });
    assert!(before_submit(&api, &cat).is_err());
    for raw in [
        " ",
        "{}",
        r#"{"segments":[]}"#,
        r#"[["a.mp4"]]"#,
        r#"{"segments":["a.mp4"],"x":1}"#,
        r#"{"segments":["a.mp4"],"segments":["b.mp4"]}"#,
        r#"{"segments":["../a.mp4"]}"#,
        r#"{"segments":["a.png"]}"#,
    ] {
        api["2"]["inputs"]["manifest_json"] = json!(raw);
        assert!(before_submit(&api, &cat).is_err());
    }
    api["2"]["inputs"]["manifest_json"] = json!(r#"{"segments":["a.mp4"]}"#);
    before_submit(&api, &cat)?;
    api["2"]["inputs"]["manifest_json"] = json!("");
    for path in ["../a.json", "https://x/y.json", "x.mp4", "a/.json"] {
        api["2"]["inputs"]["manifest_path"] = json!(path);
        assert!(before_submit(&api, &cat).is_err());
    }
    api["2"]["inputs"]["manifest_path"] = json!(["3", 0]);
    before_submit(&api, &cat)?;
    api["2"]["inputs"]["manifest_path"] = json!("");
    api["1"] = json!({"class_type":crate::vhs::COMBINE,"inputs":{"save_output":false}});
    assert!(before_submit(&api, &cat).is_err());
    api["1"]["inputs"]["save_output"] = json!(true);
    before_submit(&api, &cat)
}

#[test]
fn segments_ui_reorder_cancel_then_create_without_submit() -> Result<()> {
    let original = empty_workflow();
    let mut app = App::new(original.clone(), None, String::new());
    app.use_snapshot(catalog())?;
    let ctx = egui::Context::default();
    for last in ["取消", "创建拼接工作流"] {
        app.segments = Some(Dialog {
            // 大段粘贴后仍能点击清单、排序与确认按钮。
            typed: format!("second.mp4{}first.mp4", "\n".repeat(80)),
            ..Default::default()
        });
        for label in ["加入清单", "下移", last] {
            for _ in 0..4 {
                tick(&ctx, &mut app, vec![]);
            }
            assert!(!app.canvas_clipboard(&ctx));
            let pos = text_control(&ctx, &mut app, label, 320.);
            gesture(&ctx, &mut app, pos, pos);
        }
        assert!(app.segments.is_none());
        if last == "取消" {
            assert_eq!(app.doc, original);
        }
    }
    assert_eq!(app.tab_count(), 2);
    assert!(app.path.is_none() && app.serial == 0);
    let api = prompt::compile(&app.doc, &app.catalog)?;
    assert_eq!(api.as_object().unwrap().len(), 1);
    let input = &api["1"]["inputs"];
    assert_eq!(
        input["manifest_json"],
        r#"{"segments":["first.mp4","second.mp4"]}"#
    );
    assert_eq!(input["delete_sources"], false);
    assert_eq!(input["skip_signature_check"], false);
    assert_eq!(input["verify"], true);
    assert!(input["after"].is_null());
    app.activate(0)?;
    assert_eq!(app.doc, original);
    Ok(())
}

#[test]
fn director_export_draft_apply_and_undo() -> Result<()> {
    let mut source = parse(include_str!("../../../examples/director.json"))?;
    let node = &mut source["nodes"][0];
    let mut timeline: V = serde_json::from_str(text(&node["widgets_values"][11]))?;
    timeline["output"]["exportMode"] = json!("all");
    timeline["output"]["export_mode"] = json!("all");
    node["widgets_values"][11] = json!(timeline.to_string());
    prompt::sync_named(node, &crate::director::META);
    let mut app = App::new(source.clone(), None, String::new());
    let ctx = egui::Context::default();
    for last in ["取消", "应用到节点"] {
        app.open_director()?;
        for _ in 0..3 {
            tick(&ctx, &mut app, vec![]);
        }
        let pos = text_control(&ctx, &mut app, "分段导出", 0.);
        gesture(&ctx, &mut app, pos, pos);
        assert_eq!(app.doc, source);
        let pos = text_control(&ctx, &mut app, last, 1000.);
        gesture(&ctx, &mut app, pos, pos);
        if last == "取消" {
            assert_eq!(app.doc, source);
        }
    }
    let n = &app.doc["nodes"][0];
    let after: V = serde_json::from_str(text(&n["widgets_values"][11]))?;
    assert!(crate::director::exports_segments(&after));
    assert_eq!(after["output"]["export_mode"], "segments");
    assert_eq!(
        n["widgets_values_named"]["timeline_data"],
        n["widgets_values"][11]
    );
    app.history(false);
    assert_eq!(app.doc, source);
    Ok(())
}

/// 在原版浏览器对照中使用同一个公开示例，通过真实按钮生成供重开核对的文件。
#[test]
#[ignore = "需要 scripts/compat/director_export.py 的临时输出目录"]
fn director_export_reference() -> Result<()> {
    let folder = PathBuf::from(std::env::var_os("BETTER_CUI_DIRECTOR_EXPORT").context("目录缺失")?);
    let doc = parse(include_str!("../../../examples/director.json"))?;
    let mut app = App::new(doc, None, String::new());
    let ctx = egui::Context::default();
    for (mode, label) in [("segments", "分段导出"), ("all", "全部导出")] {
        app.open_director()?;
        for (button, x) in [(label, 0.), ("应用到节点", 1000.)] {
            for _ in 0..3 {
                tick(&ctx, &mut app, vec![]);
            }
            let pos = text_control(&ctx, &mut app, button, x);
            gesture(&ctx, &mut app, pos, pos);
        }
        let track: V = serde_json::from_str(text(&app.doc["nodes"][0]["widgets_values"][11]))?;
        assert_eq!(track["output"]["exportMode"], mode);
        write_new_json(&folder.join(format!("{mode}.json")), &app.doc)?;
    }
    Ok(())
}

/// Python 脚本在临时目录准备两次真实导出。只有测试脚本创建的随机用户和
/// 兼容节点均匹配才允许排队，防止误把拼接请求发给用户的日常服务。
#[test]
#[ignore = "需要 scripts/compat/segments_live.py 创建临时用户及红蓝视频"]
fn segments_history_live() -> Result<()> {
    const BASE: &str = "http://127.0.0.1:18199";
    let account = std::env::var("BETTER_CUI_JOIN_ACCOUNT")?;
    let users = backend::get(&backend::http(), &format!("{BASE}/users"))?;
    ensure!(
        account.starts_with("shelf_") && users["users"][&account] == "镜头组",
        "请使用隔离后端"
    );
    let cat = backend::catalog(BASE)?;
    ensure!(
        available(&cat) && cat[MANIFEST]["python_module"] == "custom_nodes.better_cui_compat",
        "兼容插件不匹配"
    );
    let mut app = App::new(empty_workflow(), None, BASE.into());
    let ctx = egui::Context::default();
    app.event(&ctx, Event::Catalog(cat));
    app.segments = Some(Dialog::default());
    let click = |app: &mut App, label: &str| {
        for _ in 0..4 {
            tick(&ctx, app, vec![]);
        }
        let pos = text_control(&ctx, app, label, 300.);
        gesture(&ctx, app, pos, pos);
    };
    click(&mut app, "读取最近输出");
    let start = std::time::Instant::now();
    while app.segments.as_ref().unwrap().pending.is_some() {
        ensure!(start.elapsed() < Duration::from_secs(35), "读取历史超时");
        std::thread::sleep(Duration::from_millis(20));
        tick(&ctx, &mut app, vec![]);
    }
    let d = app.segments.as_ref().unwrap();
    assert_eq!(
        d.recent,
        ["clips/a-blue.mp4", "clips/z-red.mp4"],
        "{}",
        d.feedback
    );
    for label in ["clips/z-red.mp4", "clips/a-blue.mp4", "创建拼接工作流"] {
        click(&mut app, label);
    }
    assert_eq!(app.serial, 0);
    assert_eq!(app.tab_count(), 2);
    let api = prompt::compile(&app.doc, &app.catalog)?;
    assert_eq!(
        api["1"]["inputs"]["manifest_json"],
        r#"{"segments":["clips/z-red.mp4","clips/a-blue.mp4"]}"#
    );
    assert_eq!(api.as_object().unwrap().len(), 1);
    app.start(true);
    let mut queued = 0;
    let mut videos = 0;
    while app.working() {
        let event = app.rx.recv_timeout(Duration::from_secs(45))?;
        if let Event::Run(_, ev) = &event {
            match ev.as_ref() {
                Event::Queued(_) => queued += 1,
                Event::Output(id, image, file, _) if id == "1" => {
                    assert!(file.media.is_some_and(|m| m.video));
                    let first = image.pixels()[0];
                    assert!(first.r() > 215 && first.b() < 32);
                    videos += 1;
                }
                _ => {}
            }
        }
        app.event(&ctx, event);
    }
    assert_eq!((queued, videos), (1, 1), "{}", app.status);
    println!("segments_live clips=2 jobs=1 outputs=1 first_frame=red");
    Ok(())
}
