//! 复用真实 egui 事件路径，所有磁盘用例只接触各自临时目录。
use super::*;
use crate::app::tests::{gesture, text_control, tick};
use egui::{Event, Key, Modifiers, pos2, vec2};
use serde_json::json;
use std::fs;

fn setup() -> (Context, App) {
    let ctx = Context::default();
    let mut app = App::new(
        crate::graph::parse(crate::SAMPLE).unwrap(),
        None,
        String::new(),
    );
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    (ctx, app)
}

#[test]
fn display_settings_roundtrip_and_runtime_overrides() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.json");
    let (ctx, mut a) = setup();
    a.load_preferences(&ctx, &path);
    a.save_preferences(&ctx);
    assert!(!path.exists());
    let original = a.doc.clone();
    let values = Values {
        mode: 0,
        zoom: 1.35,
        quick: false,
        pan: 0,
        grid: 27,
        snap: true,
        padding: 21,
        sizes: false,
        visible: true,
        colors: true,
        links: false,
        groups: false,
        bypass: false,
        errors: false,
    };
    values.apply(&ctx, &mut a.minimap);
    a.save_preferences(&ctx);
    let mut data: Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(data["Comfy.LinkRenderMode"], 0);
    assert_eq!(data["Comfy.Graph.AutoPanSpeed"], 0);
    assert_eq!(a.doc, original);
    assert!(a.undo.is_empty());
    data["future.extension"] = json!({"enabled":true});
    fs::write(&path, serde_json::to_vec(&data)?)?;
    let (next, mut b) = setup();
    b.load_preferences(&next, &path);
    assert_eq!(Values::read(&next, &b.minimap), values);
    assert_eq!(Grid::active(&next, false), Some(27.));
    let (cli, mut c) = setup();
    c.view_overrides(true, true);
    Style::parse("hidden")?.set(&cli);
    c.minimap.visible = false;
    c.load_preferences(&cli, &path);
    assert_eq!(
        Values::read(&cli, &c.minimap),
        Values {
            mode: -1,
            visible: false,
            ..values
        }
    );
    Gallery::set_sizes(&cli, true);
    c.save_preferences(&cli);
    data["Comfy.Node.AllowImageSizeDraw"] = json!(true);
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(&path)?)?, data);
    Ok(())
}

#[test]
fn bad_or_concurrently_changed_settings_cannot_be_overwritten() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.json");
    for bytes in [
        r#"{"Comfy.LinkRenderMode":3}"#,
        r#"{"Comfy.SnapToGrid.GridSize":0}"#,
        r#"{"Comfy.Graph.ZoomSpeed":0.9}"#,
        r#"{"Comfy.Graph.AutoPanSpeed":31}"#,
        r#"{"Comfy.Minimap.Visible":"true"}"#,
        "[",
    ] {
        let (ctx, mut a) = setup();
        fs::write(&path, bytes)?;
        let initial = Values::read(&ctx, &a.minimap);
        a.load_preferences(&ctx, &path);
        assert_eq!(Values::read(&ctx, &a.minimap), initial);
        assert!(a.preferences.issue.is_some());
        a.minimap.visible = true;
        a.save_preferences(&ctx);
        assert_eq!(fs::read_to_string(&path)?, bytes);
    }
    let (ctx, mut a) = setup();
    fs::write(&path, b"{}")?;
    a.load_preferences(&ctx, &path);
    fs::write(&path, b"{ }")?;
    a.minimap.visible = true;
    a.save_preferences(&ctx);
    assert!(a.preferences.issue.is_some());
    assert_eq!(fs::read(&path)?, b"{ }");
    Ok(())
}

#[test]
fn settings_mouse_clicks_update_the_canvas_and_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.json");
    let (ctx, mut a) = setup();
    a.load_preferences(&ctx, &path);
    let doc = a.doc.clone();
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    for pressed in [true, false] {
        tick(
            &ctx,
            &mut a,
            vec![Event::Key {
                key: Key::Comma,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: ctrl,
            }],
        );
    }
    for label in ["始终吸附到网格", "直角线", "在预览下方显示图片尺寸", "完成"]
    {
        for _ in 0..3 {
            tick(&ctx, &mut a, vec![]);
        }
        let p = text_control(&ctx, &mut a, label, 0.);
        gesture(&ctx, &mut a, p, p);
        a.save_preferences(&ctx);
        if label == "在预览下方显示图片尺寸" {
            assert!(!Gallery::show_sizes(&ctx), "预览开关未立即生效");
        }
    }
    assert!(a.shortcut_panel.manager_closed());
    assert_eq!(doc, a.doc);
    assert!(a.undo.is_empty() && a.serial == 0);
    let (next, mut b) = setup();
    b.load_preferences(&next, &path);
    assert_eq!(Grid::active(&next, false), Some(10.));
    assert_eq!(Style::read(&next).mode, Mode::Straight);
    assert!(!Gallery::show_sizes(&next));
    Ok(())
}

#[test]
fn wheel_speed_is_independent_of_keyboard_and_quick_zoom() {
    let (ctx, mut app) = setup();
    Navigation {
        wheel: 1.35,
        ctrl_shift: false,
    }
    .set(&ctx);
    app.canvas.zoom = 1.;
    app.canvas.offset = vec2(200., 240.);
    let anchor = pos2(750., 450.);
    let before = app.canvas.offset;
    for (delta, expected) in [(120., 1.35), (-120., 1.)] {
        tick(
            &ctx,
            &mut app,
            vec![
                Event::PointerMoved(anchor),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    source: egui::MouseWheelSource::Unknown,
                    phase: egui::TouchPhase::Move,
                    delta: vec2(0., delta),
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        assert!((app.canvas.zoom - expected).abs() < 1e-5);
        assert!(
            (app.canvas.offset - (anchor.to_vec2() - (anchor.to_vec2() - before) * expected))
                .length()
                < 0.001
        );
    }
    let m = Modifiers::CTRL | Modifiers::COMMAND | Modifiers::SHIFT;
    tick(&ctx, &mut app, vec![Event::ModifiersChanged(m)]);
    gesture(&ctx, &mut app, anchor, anchor + vec2(0., 45.));
    assert_eq!(app.canvas.zoom, 1.);
    app.canvas.step_zoom(true);
    tick(
        &ctx,
        &mut app,
        vec![Event::ModifiersChanged(Modifiers::NONE)],
    );
    assert!((app.canvas.zoom - 1.1).abs() < 1e-5);
}

/// 对照原版设置回放。使用实际输入框切换页签，保证画面搜索不隐藏快捷键，
/// 回来后查询仍在，并且被过滤掉的控件没有继续接收点击。
#[test]
fn search_settings_by_label_or_id_and_return_from_shortcuts() {
    for query in ["网格", "Comfy.SnapToGrid.GridSize"] {
        let (ctx, mut app) = setup();
        app.shortcut_panel.begin_settings(&ctx);
        let click = |app: &mut App, label: &str| {
            for _ in 0..3 {
                tick(&ctx, app, vec![]);
            }
            let p = text_control(&ctx, app, label, 0.);
            gesture(&ctx, app, p, p);
        };
        click(&mut app, "搜索设置...");
        tick(&ctx, &mut app, vec![Event::Text(query.to_owned())]);
        click(&mut app, "快捷键");
        text_control(&ctx, &mut app, "打开工作流", 0.);
        click(&mut app, "画面");
        for _ in 0..3 {
            tick(&ctx, &mut app, vec![]);
        }
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(1440., 900.),
                )),
                ..Default::default()
            },
            |ui| app.ui(ui),
        );
        output.textures_delta.clear();
        let found = |label: &str| {
            output
                .shapes
                .iter()
                .any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==label))
        };
        assert!(found("吸附网格大小"));
        assert_eq!(found("始终吸附到网格"), query == "网格");
        assert!(!found("连线渲染样式"));
        assert!(app.undo.is_empty());
    }
}
