//! 与 scripts/compat/navigation_reference.py 共用单节点场景、按下位置和位移。
//! 通过完整 egui 事件路径检查工具与导航设置的优先级，并验证相机操作不进编辑历史。
use super::tests::tick;
use super::*;
use crate::canvas::{
    camera::Navigation,
    navigation::{Left, Mode, Options, Wheel},
};
use egui::{Context, Event as Input, Modifiers, PointerButton, Vec2, pos2};

fn preset(mode: Mode) -> Options {
    let mut controls = Options::default();
    controls.preset(mode);
    controls
}

fn setup(controls: Options, zoom: f32) -> (Context, App) {
    let ctx = Context::default();
    Navigation {
        controls,
        ..Navigation::default()
    }
    .set(&ctx);
    let mut doc = empty_workflow();
    doc["last_node_id"] = json!(1);
    doc["nodes"] = json!([{
        "id":1,"type":"Start","flags":{},"mode":0,"pos":[500,420],"size":[140,78],
        "inputs":[],"outputs":[
            {"type":"IMAGE","name":"IMAGE","links":null},
            {"type":"MASK","name":"MASK","links":null},
            {"type":"IMAGE","name":"IMAGE","links":null}
        ]
    }]);
    let mut app = App::new(doc, None, String::new());
    app.catalog = json!({});
    app.canvas.fit = false;
    app.canvas.offset = Vec2::ZERO;
    app.canvas.zoom = zoom;
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    (ctx, app)
}

fn drag(controls: Options, name: &str) {
    let (ctx, mut app) = setup(controls, 1.);
    let before = app.doc.clone();
    if name.contains("selected") {
        app.canvas.selected = vec![0];
    }
    let (start, delta) = if name.ends_with("body") {
        (pos2(560., 433.), vec2(72., 48.))
    } else if name.ends_with("node") {
        (pos2(560., 405.), vec2(72., 48.))
    } else {
        (pos2(390., 310.), vec2(400., 270.))
    };
    let modifiers = if name.starts_with("ctrl") {
        Modifiers::CTRL | Modifiers::COMMAND
    } else {
        Modifiers::NONE
    };
    let button = |pos, pressed| Input::PointerButton {
        pos,
        pressed,
        modifiers,
        button: if name.starts_with("middle") {
            PointerButton::Middle
        } else {
            PointerButton::Primary
        },
    };
    let space = |pressed| Input::Key {
        key: Key::Space,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    let mut events = vec![
        Input::PointerMoved(start),
        Input::ModifiersChanged(modifiers),
    ];
    if name == "space" {
        events.push(space(true));
    }
    tick(&ctx, &mut app, events);
    tick(&ctx, &mut app, vec![button(start, true)]);
    for i in 1..=6 {
        tick(
            &ctx,
            &mut app,
            vec![Input::PointerMoved(start + delta * (i as f32 / 6.))],
        );
    }
    tick(&ctx, &mut app, vec![button(start + delta, false)]);
    let mut release = vec![Input::ModifiersChanged(Modifiers::NONE)];
    if name == "space" {
        release.push(space(false));
    }
    tick(&ctx, &mut app, release);

    let pan = match name {
        "blank" => controls.left == Left::Panning,
        "middle" | "middle_node" | "space" => true,
        _ => false,
    };
    let expected = if pan { delta } else { Vec2::ZERO };
    assert!(
        (app.canvas.offset - expected).length() < 0.001,
        "{controls:?} {name} offset={:?}",
        app.canvas.offset
    );
    assert_eq!(app.canvas.zoom, 1.);
    let selected = if pan { &[][..] } else { &[0][..] };
    assert_eq!(app.canvas.selected, selected, "{controls:?} {name}");
    // 原版在标准模式下即使按住 Ctrl 也能移动标题、主体和原有选区。
    // 旧版 Ctrl 在这些位置仍会框选，拖框与节点部分相交时选中但不移动。
    let ctrl_move =
        controls.left == Left::Select && name.starts_with("ctrl") && name != "ctrl_blank";
    if name == "node" || ctrl_move {
        assert_eq!(pair(&app.g()["nodes"][0]["pos"]), [572., 468.]);
        assert_eq!(app.undo.len(), 1);
        app.history(false);
    }
    assert!(app.undo.is_empty(), "{controls:?} {name}");
    assert_eq!(app.doc, before, "{controls:?} {name}");
}

#[test]
fn navigation_drag_profiles() {
    assert_eq!(Navigation::default().controls, preset(Mode::Legacy));
    assert_eq!(preset(Mode::Legacy).left, Left::Panning);
    assert_eq!(preset(Mode::Standard).left, Left::Select);
    assert_eq!(preset(Mode::Legacy).wheel, Wheel::Zoom);
    assert_eq!(preset(Mode::Standard).wheel, Wheel::Panning);
    for controls in [preset(Mode::Legacy), preset(Mode::Standard)] {
        for name in [
            "blank",
            "ctrl_blank",
            "node",
            "ctrl_node",
            "ctrl_body",
            "ctrl_selected_node",
            "ctrl_selected_body",
            "middle",
            "middle_node",
            "space",
        ] {
            drag(controls, name);
        }
    }
}

fn wheel(controls: Options, scale: f32, delta: Vec2, modifiers: Modifiers, ratio: f32, pan: Vec2) {
    let (ctx, mut app) = setup(controls, scale);
    let before = app.doc.clone();
    let anchor = pos2(700., 470.);
    tick(
        &ctx,
        &mut app,
        vec![
            Input::PointerMoved(anchor),
            Input::ModifiersChanged(modifiers),
            Input::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                source: egui::MouseWheelSource::Unknown,
                phase: egui::TouchPhase::Move,
                delta,
                modifiers,
            },
        ],
    );
    // LiteGraph 以世界单位保存偏移，Rust 保存屏幕单位。不同倍率下同一滚动
    // 事件对屏幕平移量影响相同。缩放则必须让光标下的世界坐标保持不变。
    let offset = pan + anchor.to_vec2() * (1. - ratio);
    for _ in 0..3 {
        assert!(
            (app.canvas.zoom - scale * ratio).abs() < 0.0001,
            "{controls:?} {delta:?} {modifiers:?}"
        );
        assert!(
            (app.canvas.offset - offset).length() < 0.001,
            "{controls:?} {delta:?} {modifiers:?} offset={:?} expected={offset:?}",
            app.canvas.offset
        );
        assert!(app.undo.is_empty() && app.canvas.selected.is_empty());
        assert_eq!(app.doc, before);
        // egui 会保留滚轮的平滑尾量，不能在后续空帧再处理一次原始滚动。
        tick(&ctx, &mut app, vec![]);
    }
}

#[test]
fn navigation_wheel_profiles() {
    let old = preset(Mode::Legacy);
    let standard = preset(Mode::Standard);
    let plain = Modifiers::NONE;
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    // DOM delta 与 egui 的符号相反。原版 120 个逻辑点对应 120.99996 屏幕位移。
    let up = vec2(0., 120.);
    let horizontal = vec2(120., 0.);
    let y = vec2(0., 120.99996);
    let x = vec2(120.99996, 0.);
    for scale in [1., 2.] {
        wheel(old, scale, up, plain, 1.1, Vec2::ZERO);
        wheel(standard, scale, up, plain, 1., y);
    }
    wheel(old, 1., -up, plain, 1. / 1.1, Vec2::ZERO);
    wheel(old, 1., up, Modifiers::SHIFT, 1.1, Vec2::ZERO);
    wheel(old, 1., horizontal, plain, 1., Vec2::ZERO);
    wheel(standard, 1., -up, plain, 1., -y);
    wheel(standard, 1., up, Modifiers::SHIFT, 1., x);
    wheel(standard, 1., horizontal, plain, 1., x);
    for controls in [old, standard] {
        wheel(controls, 1., up, ctrl, 1.1, Vec2::ZERO);
        for (extra, pan) in [(Modifiers::ALT, y), (Modifiers::SHIFT, x)] {
            let (ratio, offset) = if controls.wheel == Wheel::Panning {
                (1., pan)
            } else {
                (1.1, Vec2::ZERO)
            };
            wheel(controls, 1., up, ctrl | extra, ratio, offset);
        }
    }
}

#[test]
fn navigation_custom_independent_actions() {
    // 自定义可以只改左拖或只改滚轮。事件实际读取两个独立动作，不能以预设名分支。
    let mut select = preset(Mode::Legacy);
    select.left = Left::Select;
    select.edited();
    let mut pan = preset(Mode::Standard);
    pan.left = Left::Panning;
    pan.edited();
    for controls in [select, pan] {
        assert_eq!(controls.mode, Mode::Custom);
        drag(controls, "blank");
        drag(controls, "ctrl_node");
    }
    wheel(select, 1., vec2(0., 120.), Modifiers::NONE, 1.1, Vec2::ZERO);
    wheel(
        pan,
        1.,
        vec2(0., 120.),
        Modifiers::NONE,
        1.,
        vec2(0., 120.99996),
    );
}

/// 先按 Ctrl 再从输出端口拉线，选择模式必须让端口先处理。
/// 此处与原版一样实际连到第二个节点，不能只检查光标形状。
#[test]
fn ctrl_port_follows_left_action() -> Result<()> {
    for mode in [Mode::Legacy, Mode::Standard] {
        let (ctx, mut app) = setup(preset(mode), 1.);
        insert(
            app.edit(),
            json!({"type":"View","pos":[880,480],"size":[140,80],"flags":{},
           "inputs":[{"type":"IMAGE","name":"images","link":null}],"outputs":[]}),
        )?;
        tick(&ctx, &mut app, vec![]);
        let before = app.doc.clone();
        let modifiers = Modifiers::CTRL | Modifiers::COMMAND;
        let from = pos2(631., 434.);
        let to = pos2(890., 494.);
        let button = |pos, pressed| Input::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        tick(
            &ctx,
            &mut app,
            vec![
                Input::ModifiersChanged(modifiers),
                Input::PointerMoved(from),
                button(from, true),
            ],
        );
        for i in 1..=9 {
            tick(
                &ctx,
                &mut app,
                vec![Input::PointerMoved(from.lerp(to, i as f32 / 9.))],
            );
        }
        tick(&ctx, &mut app, vec![button(to, false)]);
        if mode == Mode::Standard {
            verify_links(app.g())?;
            let links = list(&app.g()["links"]);
            assert_eq!(links.len(), 1);
            assert_eq!(links[0], json!([1, 1, 0, 2, 0, "IMAGE"]));
            assert_eq!(app.undo.len(), 1);
            app.history(false);
        }
        assert_eq!(app.doc, before);
        assert!(app.undo.is_empty());
    }
    Ok(())
}
