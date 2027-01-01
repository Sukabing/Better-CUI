//! 与原版浏览器脚本共用端口偏移和键盘顺序。真实鼠标按下与首次移动分帧，
//! 避免在同一帧修改修饰键掩盖阈值前松开 Shift 的回归。
use super::*;

fn modifiers(key: &str) -> Modifiers {
    match key {
        "" => Modifiers::NONE,
        "Shift" => Modifiers::SHIFT,
        "Alt" => Modifiers::ALT,
        "Control" | "AfterControl" => Modifiers::CTRL | Modifiers::COMMAND,
        "Control+Shift" => Modifiers::CTRL | Modifiers::COMMAND | Modifiers::SHIFT,
        _ => panic!("未知修饰键 {key}"),
    }
}

fn replay(zoom: f32, export: Option<&std::path::Path>) -> Result<()> {
    let cases: V = serde_json::from_str(include_str!("../../../scripts/compat/port_drag.json"))?;
    assert_eq!(list(&cases).len(), 29);
    // 先按默认配置回放，再单独导出两个启用快捷留线的扩展结果。
    // 两套操作复用相同坐标与按键，防止自有扩展遮住原版的默认行为。
    let defaults = list(&cases).iter().map(|case| (case, false));
    let extra = list(&cases)
        .iter()
        .filter(|case| case[7] == "park")
        .map(|case| (case, true));
    for (case, shortcut) in defaults.chain(extra) {
        let name = text(&case[0]);
        let ctx = Context::default();
        if shortcut {
            crate::canvas::release::set_park(&ctx, true);
        }
        let mut app = sample(&ctx, parse(crate::SAMPLE)?);
        // 搜索节点时禁用目录请求，整个回放只使用仓库样例。
        app.catalog = json!({});
        app.canvas.zoom = zoom;
        tick(&ctx, &mut app, vec![]);
        let before = app.doc.clone();
        let geometry = crate::canvas::Geometry::new(app.g(), &app.catalog, &[]);
        let at = |key: &str| {
            let (idx, out) = match key {
                "out" => (0, true),
                "out2" => (1, true),
                "in" => (4, false),
                "in2" => (5, false),
                "widget" => (0, false),
                "blank" => return pos2(495., -80.) * zoom + app.canvas.offset,
                _ => panic!("未知端口 {key}"),
            };
            geometry.socket_position(idx, out, 0).unwrap() * zoom + app.canvas.offset
        };
        let start = at(text(&case[1])) + vec2(num(&case[3]), num(&case[4])) * zoom;
        let end = match text(&case[2]) {
            "nudge" => start + vec2(45., 30.) * zoom,
            // 拖动缩放按屏幕逻辑像素计算，不能把当前倍率再乘进位移。
            "zoom" => start + vec2(24., 38.),
            "click" => start,
            key => at(key),
        };
        let down = modifiers(text(&case[5]));
        let moving = modifiers(text(&case[6]));
        let button = |pos, pressed, modifiers| Input::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        let kind = if case[7] == "park" && !shortcut {
            "search"
        } else {
            text(&case[7])
        };
        let source = if case[1] == "in" { 4 } else { 0 };
        tick(
            &ctx,
            &mut app,
            vec![
                Input::ModifiersChanged(down),
                Input::PointerMoved(start),
                button(start, true, down),
            ],
        );
        // 原版在按下时已经选中副本，尚未拖动就松开 Alt 也不能回到起线状态。
        if kind == "clone" {
            assert_eq!(app.canvas.selected, [6], "{name}");
            assert_eq!(list(&app.g()["nodes"]).len(), 7, "{name}");
            assert_eq!(app.g()["links"], before["links"], "{name}");
        }
        if case[6] == "AfterControl" {
            // 与按下鼠标后、尚未移动时按 Ctrl 的 late_ctrl 区分开。
            tick(
                &ctx,
                &mut app,
                vec![Input::PointerMoved(start + vec2(60., 10.))],
            );
        }
        tick(
            &ctx,
            &mut app,
            vec![
                Input::ModifiersChanged(moving),
                Input::PointerMoved(start.lerp(end, 0.5)),
            ],
        );
        tick(&ctx, &mut app, vec![Input::PointerMoved(end)]);
        tick(&ctx, &mut app, vec![button(end, false, moving)]);

        verify_links(app.g())?;
        assert_eq!(app.search.is_some(), kind == "search", "{name} z={zoom}");
        if kind == "search" && case[7] == "park" {
            // 原版在鼠标松开后仍处于接线状态，搜索框收到焦点。Esc 完整取消，
            // 不写入浮线、撤销点或空的扩展字段。
            tick(
                &ctx,
                &mut app,
                vec![Input::ModifiersChanged(Modifiers::NONE)],
            );
            tick(&ctx, &mut app, vec![]);
            assert!(app.canvas.pending_link.is_some() && ctx.egui_wants_keyboard_input());
            crate::app::release_tests::escape(&ctx, &mut app);
            tick(&ctx, &mut app, vec![]);
            assert!(app.search.is_none() && app.canvas.pending_link.is_none());
            assert!(app.undo.is_empty() && !ctx.egui_wants_keyboard_input());
        }
        let expected = match kind {
            "transfer" => [2, 2, 5],
            "append" => [1, 2, 1],
            "move_first" => [0, 2, 1],
            "move_second" => [1, 0, 2],
            "select" | "zoom" => {
                let ids: Vec<_> = app
                    .canvas
                    .selected
                    .iter()
                    .map(|&idx| app.g()["nodes"][idx]["id"].clone())
                    .collect();
                let (selected, scale) = if kind == "select" {
                    (case[8].clone(), zoom)
                } else {
                    (json!([]), if moving.shift { zoom - 0.38 } else { zoom })
                };
                assert_eq!(json!(ids), selected, "{name}");
                assert!((app.canvas.zoom - scale).abs() < 0.001, "{name}");
                assert!(app.canvas.wires.is_none() && app.undo.is_empty(), "{name}");
                [1, 2, 5]
            }
            "park" => {
                // 扩展操作只新增一条浮线，参与执行的五条普通边仍与原版一致。
                let routes = crate::routes::Routes::read(app.g())?;
                assert_eq!(routes.floating.len(), 1, "{name}");
                assert_eq!(routes.floating[0].out(), case[1] == "out");
                assert_eq!(routes.floating[0].owner(), &json!(1));
                assert_eq!(app.g()["links"], before["links"]);
                [1, 2, 5]
            }
            "clone" => {
                let nodes = list(&app.g()["nodes"]);
                assert_eq!(nodes.len(), 7, "{name}");
                assert_eq!(&nodes[..6], list(&before["nodes"]), "{name}");
                assert_eq!(app.g()["links"], before["links"], "{name}");
                let copy = &nodes[6];
                assert_eq!(app.canvas.selected, [6], "{name}");
                assert_eq!(copy["type"], nodes[source]["type"]);
                assert_eq!(copy["widgets_values"], nodes[source]["widgets_values"]);
                let [x, y] = pair(&nodes[source]["pos"]);
                let expected = if start == end {
                    [x + 5., y + 5.]
                } else {
                    [x + 50., y + 35.]
                };
                assert_eq!(pair(&copy["pos"]), expected, "{name} z={zoom}");
                assert!(list(&copy["inputs"]).iter().all(|s| s["link"].is_null()));
                assert!(
                    list(&copy["outputs"])
                        .iter()
                        .all(|s| list(&s["links"]).is_empty())
                );
                [1, 2, 5]
            }
            "node" | "control" | "search" => {
                assert_eq!(app.g()["links"], before["links"], "{name}");
                assert_eq!(
                    app.g()["nodes"][source]["pos"] != before["nodes"][source]["pos"],
                    kind == "node",
                    "{name}"
                );
                assert_eq!(
                    app.g()["nodes"][0]["widgets_values"] != before["nodes"][0]["widgets_values"],
                    kind == "control",
                    "{name}"
                );
                [1, 2, 5]
            }
            _ => panic!("未知操作 {kind}"),
        };
        let origin = |id: u64, input: u64| {
            list(&app.g()["links"])
                .iter()
                .find(|l| l[3] == id && l[4] == input)
                .map_or(0, |l| l[1].as_u64().unwrap())
        };
        assert_eq!(
            [origin(5, 0), origin(5, 1), origin(6, 0)],
            expected,
            "{name} z={zoom}"
        );
        if let Some(dir) = export {
            std::fs::write(
                dir.join(format!(
                    "{name}-{}.json",
                    if shortcut { "extra" } else { "rust" }
                )),
                serde_json::to_vec(&app.doc)?,
            )?;
        }
        if !matches!(kind, "search" | "select" | "zoom") {
            assert_eq!(app.undo.len(), 1, "{name}");
            app.history(false);
        }
        assert_eq!(app.doc, before, "{name} z={zoom}");
    }
    Ok(())
}

/// 扩展手势只更换目标输入的来源。按下后松开三个键，也不能退化为克隆或断线。
#[test]
fn reverse_connected_input_after_clone_shortcut() -> Result<()> {
    let ctx = Context::default();
    crate::canvas::release::set_reverse(&ctx, true);
    let mut app = sample(&ctx, parse(crate::SAMPLE)?);
    let before = app.doc.clone();
    let geometry = crate::canvas::Geometry::new(app.g(), &app.catalog, &[]);
    let from = geometry.socket_position(4, false, 0).unwrap() + app.canvas.offset;
    let to = geometry.socket_position(1, true, 0).unwrap() + app.canvas.offset;
    let chord = modifiers("Control") | Modifiers::ALT | Modifiers::SHIFT;
    let button = |pos, pressed, modifiers| Input::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers,
    };
    tick(
        &ctx,
        &mut app,
        vec![
            Input::ModifiersChanged(chord),
            Input::PointerMoved(from),
            button(from, true, chord),
        ],
    );
    assert_eq!(app.doc, before);
    tick(
        &ctx,
        &mut app,
        vec![
            Input::ModifiersChanged(Modifiers::NONE),
            Input::PointerMoved(to),
        ],
    );
    tick(&ctx, &mut app, vec![button(to, false, Modifiers::NONE)]);
    verify_links(app.g())?;
    assert_eq!(list(&app.g()["nodes"]).len(), 6);
    assert_eq!(app.g()["nodes"][1]["outputs"][0]["links"], json!([3, 6]));
    assert_eq!(app.g()["nodes"][4]["inputs"][0]["link"], 6);
    assert_eq!(app.undo.len(), 1);
    app.history(false);
    assert_eq!(app.doc, before);
    Ok(())
}

#[test]
fn pointer_down_and_slot_bounds() -> Result<()> {
    for z in [0.75, 1.] {
        replay(z, None)?;
    }
    Ok(())
}

#[test]
#[ignore = "由 scripts/compat/port_drag.py 在原版重开工作流"]
fn export_for_browser() -> Result<()> {
    let folder = std::path::PathBuf::from(std::env::var("BETTER_CUI_PORT_DRAG")?);
    replay(1., Some(&folder))
}
