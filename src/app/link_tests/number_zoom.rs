//! 同一路径在一帧内合并送达或逐帧送达，都应与 LiteGraph 的逐次移动结果一致。
use super::*;

#[test]
fn number_drag_across_arrows_at_four_scales() -> Result<()> {
    let cases: V = serde_json::from_str(include_str!("../../../scripts/compat/number_zoom.json"))?;
    assert_eq!(list(&cases).len(), 4);
    let doc = parse(include_str!("../../../examples/reroute-branches.json"))?;
    for row in list(&cases) {
        let z = num(&row[0]);
        for mode in 1..=4 {
            for combined in [false, true] {
                let ctx = Context::default();
                let mut app = sample(&ctx, doc.clone());
                app.canvas.zoom = z;
                app.canvas.offset = vec2(200., 250.);
                tick(&ctx, &mut app, vec![]);
                let x = if mode == 3 { 20. } else { 110. };
                let from = pos2(x, 36.) * z + app.canvas.offset;
                let button = |pos, pressed| Input::PointerButton {
                    button: PointerButton::Primary,
                    pos,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                tick(
                    &ctx,
                    &mut app,
                    vec![Input::PointerMoved(from), button(from, true)],
                );
                // 中心向右、中心向左、从左箭头向右，以及向右后原路折返四步。
                let mut events = vec![];
                let mut end = from;
                for i in 1..=if mode == 4 { 14 } else { 10 } {
                    let dx = if i <= 10 { i } else { 20 - i };
                    end = from + vec2(dx as f32 * if mode == 2 { -10. } else { 10. }, 0.);
                    events.push(Input::PointerMoved(end));
                    if !combined {
                        tick(&ctx, &mut app, std::mem::take(&mut events));
                    }
                }
                if combined {
                    tick(&ctx, &mut app, events);
                }
                assert_eq!(app.doc, doc);
                tick(&ctx, &mut app, vec![button(end, false)]);
                let mut expected = doc.clone();
                expected["nodes"][0]["widgets_values"][0] = row[mode].clone();
                assert_eq!(
                    app.doc["nodes"][0]["widgets_values"][0], row[mode],
                    "z={z} mode={mode} combined={combined}"
                );
                assert_eq!(app.doc, expected);
                assert_eq!(app.undo.len(), 1);
                app.history(false);
                assert_eq!(app.doc, doc);
            }
        }
    }
    Ok(())
}
