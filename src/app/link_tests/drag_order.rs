//! 与原版鼠标脚本共享起终点及期望选区。特意在按下和移动之间切换 Ctrl，
//! 覆盖尚未跨过 egui 拖动阈值的时间段。全程仅编辑仓库示例的内存副本。
use super::*;

#[test]
fn ctrl_press_before_drag_threshold() -> Result<()> {
    let cases: V = serde_json::from_str(include_str!("../../../scripts/compat/drag_order.json"))?;
    assert_eq!(list(&cases).len(), 16);
    let original = parse(include_str!("../../../examples/reroute-branches.json"))?;
    for row in list(&cases) {
        let name = text(&row[0]);
        let mode = text(&row[3]);
        let kind = text(&row[4]);
        let ctx = Context::default();
        let mut app = sample(&ctx, original.clone());
        let offset = vec2(145., 245.);
        app.canvas.offset = offset;
        // 预先选中最右侧的预览节点。平移、调值和拉伸都不应打断之前的选择。
        app.canvas.selected = vec![5];
        tick(&ctx, &mut app, vec![]);
        let start = egui::Pos2::from(pair(&row[1])) + offset;
        let end = egui::Pos2::from(pair(&row[2])) + offset;
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let down = if mode == "early" {
            ctrl
        } else {
            Modifiers::NONE
        };
        let moving = if mode == "late" {
            ctrl
        } else {
            Modifiers::NONE
        };
        let button = |pos, pressed, modifiers| Input::PointerButton {
            pos,
            pressed,
            modifiers,
            button: PointerButton::Primary,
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
        tick(&ctx, &mut app, vec![Input::ModifiersChanged(moving)]);
        tick(&ctx, &mut app, vec![Input::PointerMoved(end)]);
        tick(&ctx, &mut app, vec![button(end, false, moving)]);
        let ids: Vec<_> = app
            .canvas
            .selected
            .iter()
            .map(|&i| app.g()["nodes"][i]["id"].clone())
            .collect();
        let mut points: Vec<_> = app.canvas.points.iter().copied().collect();
        points.sort_unstable();
        assert_eq!(json!(ids), row[5], "{name} nodes");
        assert_eq!(json!(points), row[6], "{name} points");
        let delta = end - start;
        let shifted = if kind == "pan" {
            offset + delta
        } else {
            offset
        };
        assert_eq!(app.canvas.offset, shifted, "{name} viewport");
        assert_eq!(app.g()["links"], original["links"], "{name} links");
        verify_links(app.g())?;
        let node = &app.g()["nodes"][0];
        match kind {
            "select" | "pan" => assert!(app.undo.is_empty(), "{name}"),
            "number" => assert_eq!(node["widgets_values"][0], 813, "{name}"),
            "point" => assert_eq!(
                pair(&app.g()["extra"]["reroutes"][0]["pos"]),
                pair(&row[2]),
                "{name}"
            ),
            "node" | "resize" => {
                assert_eq!(pair(&node["pos"]), [delta.x, delta.y], "{name}");
                if kind == "resize" {
                    assert_eq!(pair(&node["size"]), [260., 162.], "{name}");
                }
            }
            _ => panic!("未知手势 {kind}"),
        }
        if !matches!(kind, "pan" | "select") {
            assert_eq!(app.undo.len(), 1, "{name}");
            app.history(false);
        }
        assert_eq!(app.doc, original, "{name} undo");
    }
    Ok(())
}
