//! 同一路径在一帧内合并送达或逐帧送达，都应与 LiteGraph 的逐次移动结果一致。
use super::*;

/// 单帧可能积压多次 move。即使最终位置仍在起点的越界侧，
/// 反向移动也要立即生效，且不向撤销栈写入中途到达的上下限。
#[test]
fn number_reverse_at_limits() -> Result<()> {
    let cases: V =
        serde_json::from_str(include_str!("../../../scripts/compat/number_limits.json"))?;
    assert_eq!(list(&cases).len(), 8);
    for case in list(&cases) {
        let idx = case[0].as_u64().unwrap() as usize - 1;
        let mut doc = parse(include_str!("../../../examples/reroute-branches.json"))?;
        doc["nodes"][idx]["widgets_values"][0] = case[1].clone();
        for combined in [false, true] {
            let ctx = Context::default();
            let mut app = sample(&ctx, doc.clone());
            let mut at = pos2(110., if idx == 0 { 36. } else { 470. }) + app.canvas.offset;
            let button = |pos, pressed| Input::PointerButton {
                button: PointerButton::Primary,
                pos,
                pressed,
                modifiers: Modifiers::NONE,
            };
            tick(
                &ctx,
                &mut app,
                vec![Input::PointerMoved(at), button(at, true)],
            );
            let mut events = Vec::new();
            for dx in list(&case[2]) {
                at.x += num(dx);
                events.push(Input::PointerMoved(at));
                if !combined {
                    tick(&ctx, &mut app, std::mem::take(&mut events));
                }
            }
            if combined {
                tick(&ctx, &mut app, events);
            }
            assert_eq!(app.doc, doc);
            tick(&ctx, &mut app, vec![button(at, false)]);
            let expected = list(&case[3]).last().unwrap();
            assert_eq!(
                &app.doc["nodes"][idx]["widgets_values"][0], expected,
                "case={case} combined={combined}"
            );
            assert_eq!(app.undo.len(), 1);
            app.history(false);
            assert_eq!(app.doc, doc);
        }
    }
    Ok(())
}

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
