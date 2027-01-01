//! 先从空白搜索创建分支，再用画布连线、控件弹窗选择和断线操作核对状态。
//! 参考图仅用于断言，不能把浏览器生成的节点直接塞进被测图。
use super::*;
use std::fs;

fn check(app: &App, data: &V, stage: &str) -> Result<()> {
    verify_links(&app.doc)?;
    let expected = &data[stage]["serialized"];
    let actual = &app.g()["nodes"][6];
    for k in ["id", "type", "size", "widgets_values"] {
        assert_eq!(actual[k], expected[k], "{stage} {k}");
    }
    for side in ["inputs", "outputs"] {
        let ports = list(&actual[side]);
        assert_eq!(ports.len(), list(&expected[side]).len(), "{stage} {side}");
        for (idx, port) in ports.iter().enumerate() {
            for field in ["name", "type", "link"] {
                assert_eq!(
                    port[field], expected[side][idx][field],
                    "{stage} {side} {idx} {field}"
                );
            }
        }
    }
    let api = prompt::export_graph(&app.doc, &app.catalog)?;
    assert_eq!(
        api["7"]["inputs"], data[stage]["output"]["inputs"],
        "{stage} API"
    );
    println!(
        "branch stage={stage} ports={} choices={}",
        list(&actual["inputs"]).len(),
        crate::graph::branch::choices(actual).len()
    );
    Ok(())
}

pub(super) fn replay() -> Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("BETTER_CUI_BRANCH_DIR")?);
    let mut data: V = serde_json::from_slice(&fs::read(dir.join("branch-ref.json"))?)?;
    let ctx = Context::default();
    let mut app = App::new(data["initial"].take(), None, String::new());
    app.catalog = data["catalog"].take();
    app.canvas.fit = false;
    app.canvas.zoom = 1.;
    app.canvas.offset = vec2(145., 180.);
    picker::set_follow(&ctx, false);
    app.open_picker(pos2(850., 395.), None)?;
    for _ in 0..4 {
        tick(&ctx, &mut app, vec![]);
    }
    tick(&ctx, &mut app, vec![Input::Text("=BranchNode".into())]);
    find_shortcut(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    check(&app, &data, "blank")?;
    // 用实际插口几何定位，避免预先给图写好目标类型或跳过动态增槽。
    for source in 0..2 {
        let geometry = crate::canvas::Geometry::new(app.g(), &app.catalog, &[]);
        let at = |i, out, j| {
            geometry.socket_position(i, out, j).unwrap() * app.canvas.zoom + app.canvas.offset
        };
        let (from, to) = (at(source, true, 0), at(6, false, source));
        gesture(&ctx, &mut app, from, to);
        check(&app, &data, if source == 0 { "1" } else { "2" })?;
    }
    let layout = crate::canvas::Geometry::new(app.g(), &app.catalog, &[]);
    let center = layout.socket_position(6, false, 3).unwrap() + app.canvas.offset + vec2(125., 0.);
    gesture(&ctx, &mut app, center, center);
    ensure!(app.choice_list.opened, "分支选择器未打开");
    find_shortcut(&ctx, &mut app, Key::ArrowDown, Modifiers::NONE);
    find_shortcut(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    check(&app, &data, "select2")?;
    serde_json::to_writer(fs::File::create_new(dir.join("edited.json"))?, &app.doc)?;
    let selected = app.doc.clone();
    app.action(Action::Detach(json!(6)))?;
    check(&app, &data, "drop0")?;
    // 第一个分支移除后，第二条边必须前移，但原选择文本仍保留。
    let doc: V = serde_json::from_slice(&serde_json::to_vec(&app.doc)?)?;
    let mut reopened = App::new(doc, None, String::new());
    reopened.catalog = app.catalog.clone();
    check(&reopened, &data, "reopen")?;
    reopened.action(Action::Detach(json!(7)))?;
    check(&reopened, &data, "drop1")?;
    app.history(false);
    assert_eq!(app.doc, selected);
    Ok(())
}
