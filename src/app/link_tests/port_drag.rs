//! 与原版浏览器脚本共用端口偏移和键盘顺序。真实鼠标按下与首次移动分帧，
//! 避免在同一帧修改修饰键掩盖阈值前松开 Shift 的回归。
use super::*;

fn modifiers(key: &str) -> Modifiers {
    match key {
        "" => Modifiers::NONE,
        "Shift" => Modifiers::SHIFT,
        "Alt" => Modifiers::ALT,
        "Control" => Modifiers::CTRL | Modifiers::COMMAND,
        _ => panic!("未知修饰键 {key}"),
    }
}

fn replay(zoom: f32, export: Option<&std::path::Path>) -> Result<()> {
    let cases: V = serde_json::from_str(include_str!("../../../scripts/compat/port_drag.json"))?;
    assert_eq!(list(&cases).len(), 11);
    for case in list(&cases) {
        let name = text(&case[0]);
        let ctx = Context::default();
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
        let end = at(text(&case[2]));
        let down = modifiers(text(&case[5]));
        let moving = modifiers(text(&case[6]));
        let button = |pos, pressed, modifiers| Input::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        tick(
            &ctx,
            &mut app,
            vec![
                Input::ModifiersChanged(down),
                Input::PointerMoved(start),
                button(start, true, down),
            ],
        );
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
        let kind = text(&case[7]);
        assert_eq!(app.search.is_some(), kind == "search", "{name} z={zoom}");
        let expected = match kind {
            "transfer" => [2, 2, 5],
            "append" => [1, 2, 1],
            "move_first" => [0, 2, 1],
            "move_second" => [1, 0, 2],
            "node" | "control" | "search" => {
                assert_eq!(app.g()["links"], before["links"], "{name}");
                let idx = if case[1] == "in" { 4 } else { 0 };
                assert_eq!(
                    app.g()["nodes"][idx]["pos"] != before["nodes"][idx]["pos"],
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
                dir.join(format!("{name}-rust.json")),
                serde_json::to_vec(&app.doc)?,
            )?;
        }
        if kind != "search" {
            assert_eq!(app.undo.len(), 1, "{name}");
            app.history(false);
        }
        assert_eq!(app.doc, before, "{name} z={zoom}");
    }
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
