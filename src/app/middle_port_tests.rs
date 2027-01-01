//! 与 scripts/compat/middle_port.py 回放同一组操作。端口与新节点坐标来自
//! 原版梯度图，不用待测的布局或插入公式生成期望值，避免两处偏差相互抵消。
use super::tests::tick;
use super::*;
use crate::canvas::camera::Navigation;
use egui::{Context, Event as Input, Modifiers, PointerButton, pos2};
use std::path::Path;

fn setup(name: &str) -> Result<(Context, App)> {
    let ctx = Context::default();
    let mut doc = parse(crate::SAMPLE)?;
    if name == "fold" {
        doc["nodes"][0]["flags"]["collapsed"] = json!(true);
    }
    let mut app = App::new(doc, None, String::new());
    // 注册可接收和可输出的类型，不请求后端，也不让测试目录改变样例的控件布局。
    app.catalog = json!({
        "PortSource": {"output":["IMAGE","INT","MASK"],"input":{"required":{}}},
        "PortSink": {"output":[],"input":{"required":{"image":["IMAGE"]}}}
    });
    app.canvas.fit = false;
    app.canvas.zoom = if name == "zoom" { 2. } else { 1. };
    app.canvas.offset = vec2(145., 180.) * app.canvas.zoom;
    if name == "off" {
        Navigation {
            middle_reroute: false,
            ..Navigation::default()
        }
        .set(&ctx);
    }
    app.canvas.set_hand_mode(&ctx, name == "lock");
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    Ok((ctx, app))
}

/// 中键按下只记录候选。拖过阈值必须丢弃候选并平移，松手时不应再创建节点。
fn middle(ctx: &Context, app: &mut App, at: Pos2, name: &str) {
    let before = app.doc.clone();
    let offset = app.canvas.offset;
    let start = at * app.canvas.zoom + offset;
    let button = |pos, pressed| Input::PointerButton {
        pos,
        pressed,
        button: PointerButton::Middle,
        modifiers: Modifiers::NONE,
    };
    tick(
        ctx,
        app,
        vec![Input::PointerMoved(start), button(start, true)],
    );
    assert_eq!(app.doc, before, "{name} down");
    assert!(app.undo.is_empty(), "{name} down");
    let mut end = start;
    if name == "drag" {
        end += vec2(42., 26.);
        for i in 1..=6 {
            tick(
                ctx,
                app,
                vec![Input::PointerMoved(start.lerp(end, i as f32 / 6.))],
            );
        }
    }
    tick(ctx, app, vec![button(end, false)]);
    tick(ctx, app, vec![]);
    assert!(
        (app.canvas.offset - offset - (end - start)).length() < 0.001,
        "{name}"
    );
    assert!(app.search.is_none() && app.canvas.wires.is_none(), "{name}");
}

fn replay(export: Option<&Path>) -> Result<()> {
    // 输入侧预期为被替换的旧边 ID，0 表示原来没有线。向输出侧追加时保留原边。
    let output = |y| Some(([260., y], 0, json!([6, 1, 0, 7, 0, "IMAGE"])));
    let input = |slot, y, kind: &str| Some(([450., y], 2 + slot, json!([6, 7, 0, 5, slot, kind])));
    let cases = [
        ("out", pos2(221., 14.), output(-1.)),
        ("in", pos2(630., 154.), input(0, 30.666666, "IMAGE")),
        (
            "last",
            pos2(951., 154.),
            Some(([771., 139.], 5, json!([6, 7, 0, 6, 0, "IMAGE"]))),
        ),
        ("mask", pos2(630., 194.), input(2, 114., "MASK")),
        // 中键命中矩形宽于左键拖线，宽度控件的中心向右 8 个单位仍能接线。
        (
            "widget",
            pos2(18., 36.),
            Some(([-170., -76.5], 0, json!([6, 7, 0, 1, 0, "INT"]))),
        ),
        ("out_left", pos2(206., 5.), output(-10.)),
        ("out_miss", pos2(205., 14.), None),
        ("out_edge", pos2(231., 14.), None),
        ("in_right", pos2(644., 154.), input(0, 30.666666, "IMAGE")),
        ("in_miss", pos2(645., 154.), None),
        ("next", pos2(630., 164.), input(1, 62.333332, "IMAGE")),
        ("drag", pos2(221., 14.), None),
        ("off", pos2(221., 14.), None),
        ("lock", pos2(221., 14.), None),
        ("fold", Pos2::ZERO, None),
        ("zoom", pos2(207., 22.), output(7.)),
    ];
    for (name, mut at, expected) in cases {
        let (ctx, mut app) = setup(name)?;
        if name == "fold" {
            // 标题宽度受本地字体影响，和浏览器一样从折叠后的输出向内点 5 个单位。
            at = crate::canvas::Geometry::new(app.g(), &app.catalog, &[])
                .socket_position(0, true, 0)
                .unwrap()
                - vec2(5., 0.);
        }
        let before = app.doc.clone();
        middle(&ctx, &mut app, at, name);
        assert!(app.canvas.selected.is_empty(), "{name}");
        verify_links(app.g())?;
        if let Some(([x, y], removed, edge)) = expected {
            let nodes = list(&app.g()["nodes"]);
            assert_eq!(nodes.len(), 7, "{name}");
            let added = &nodes[6];
            assert_eq!(added["type"], "Reroute", "{name}");
            assert_eq!(added["id"], 7, "{name}");
            // 仅已接上游时锁定输出类型。控件链的占位标记不能泄漏到普通输入。
            assert_eq!(added["inputs"][0]["type"], "*", "{name}");
            let ty = if edge[1] == 7 { "*" } else { "IMAGE" };
            assert_eq!(added["outputs"][0]["type"], ty, "{name}");
            let widget = &added["inputs"][0]["widget"];
            if name == "widget" {
                assert_eq!(widget, &json!({"name":"value"}));
            } else {
                assert!(widget.is_null(), "{name}");
            }
            assert_eq!(pair(&added["size"]), [75., 26.], "{name}");
            let [u, v] = pair(&added["pos"]);
            assert!(
                (u - x).abs() < 0.0001 && (v - y).abs() < 0.0001,
                "{name} pos=({u},{v})"
            );
            let mut links = before["links"].clone();
            let rows = links.as_array_mut().unwrap();
            rows.retain(|l| l[0] != removed);
            rows.push(edge);
            assert_eq!(app.g()["links"], links, "{name}");
            assert_eq!(app.undo.len(), 1, "{name}");
            let after = app.doc.clone();
            app.history(false);
            assert_eq!(app.doc, before, "{name} undo");
            app.history(true);
            assert_eq!(app.doc, after, "{name} redo");
        } else {
            assert!(app.undo.is_empty(), "{name}");
            assert_eq!(app.doc, before, "{name}");
        }
        if let Some(dir) = export {
            let path = dir.join(format!("{name}.json"));
            serde_json::to_writer(std::fs::File::create_new(path)?, &app.doc)?;
        }
    }
    Ok(())
}

#[test]
fn middle_port_browser_cases() -> Result<()> {
    replay(None)
}

#[test]
fn middle_port_preserves_selection() -> Result<()> {
    // 原版并不自动选中新生成的 Reroute，包括源节点自身在多选中的情况。
    for (name, at, idx) in [("out", pos2(221., 14.), 0), ("in", pos2(630., 154.), 4)] {
        for selected in [vec![idx], vec![1], vec![1, idx]] {
            let (ctx, mut app) = setup(name)?;
            app.canvas.selected = selected.clone();
            tick(&ctx, &mut app, vec![]);
            middle(&ctx, &mut app, at, name);
            assert_eq!(app.undo.len(), 1);
            assert_eq!(app.canvas.selected, selected, "{name}");
            app.history(false);
            assert_eq!(app.canvas.selected, selected, "{name} undo");
            app.history(true);
            assert_eq!(app.canvas.selected, selected, "{name} redo");
        }
    }
    Ok(())
}

#[test]
fn middle_port_quick_click_and_stale_input() -> Result<()> {
    let button = |pos, pressed| Input::PointerButton {
        pos,
        pressed,
        button: PointerButton::Middle,
        modifiers: Modifiers::NONE,
    };
    let (ctx, mut app) = setup("out_left")?;
    // 释放点越过热区一格但没有达到拖动阈值。按下与释放由同一轮窗口更新消费。
    let at = pos2(206., 5.) + app.canvas.offset;
    let release = at - vec2(1., 0.);
    tick(
        &ctx,
        &mut app,
        vec![
            Input::PointerMoved(at),
            button(at, true),
            Input::PointerMoved(release),
            button(release, false),
        ],
    );
    assert_eq!(app.undo.len(), 1);
    assert_eq!(pair(&app.g()["nodes"][6]["pos"]), [260., -10.]);
    verify_links(app.g())?;

    let (ctx, mut app) = setup("in")?;
    let at = pos2(630., 154.) + app.canvas.offset;
    tick(
        &ctx,
        &mut app,
        vec![Input::PointerMoved(at), button(at, true)],
    );
    // 动态端口在两帧之间发生变化。取消候选，不能替换新状态或留下孤立节点。
    disconnect(app.edit(), &json!(2));
    let changed = app.doc.clone();
    tick(&ctx, &mut app, vec![button(at, false)]);
    assert!(app.undo.is_empty());
    assert_eq!(app.doc, changed);
    verify_links(app.g())
}

#[test]
fn middle_port_undeclared_directions() -> Result<()> {
    for (out, at) in [(true, pos2(221., 14.)), (false, pos2(630., 154.))] {
        let (ctx, mut app) = setup("unknown")?;
        // 仅对当前方向有声明，缺少对侧可接类型。同名类型出现在目录里并不足以建议节点。
        let ty = "MIDDLE_TEST_UNKNOWN";
        disconnect(app.edit(), &json!(2));
        if out {
            app.edit()["nodes"][0]["outputs"][0]["type"] = json!(ty);
            app.catalog["PortSource"]["output"] = json!([ty]);
        } else {
            app.edit()["nodes"][4]["inputs"][0]["type"] = json!(ty);
            app.catalog["PortSink"]["input"]["required"]["image"] = json!([ty]);
        }
        tick(&ctx, &mut app, vec![]);
        let before = app.doc.clone();
        middle(&ctx, &mut app, at, "unknown");
        verify_links(app.g())?;
        assert_eq!(app.doc, before, "output={out}");
        assert!(app.undo.is_empty());
    }
    Ok(())
}

#[test]
#[ignore = "由 scripts/compat/middle_port.py 在原版重开工作流"]
fn middle_port_export() -> Result<()> {
    let dir = PathBuf::from(std::env::var("BETTER_CUI_MIDDLE_PORT_DIR")?);
    replay(Some(&dir))
}
