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

/// 设置页打开、筛选或切换后等待浮层布局稳定，按实际绘出的文字位置点击。
fn click_setting(ctx: &Context, app: &mut App, label: &str) {
    for _ in 0..3 {
        tick(ctx, app, vec![]);
    }
    let p = text_control(ctx, app, label, 0.);
    gesture(ctx, app, p, p);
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
        controls: Default::default(),
        release: release::Options {
            plain: release::Behavior::None,
            shift: release::Behavior::Search,
            count: 100,
        },
        reverse_link: true,
        park_on_ctrl: true,
        follow_cursor: false,
        node_preview: false,
        mode: 0,
        zoom: 1.35,
        quick: false,
        pan: 0,
        grid: 27,
        snap: true,
        padding: 21,
        sizes: false,
        middle_reroute: false,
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

/// 升级时读取旧文件不补写默认值。实际切换后必须与原版一样立即生效，
/// 重启恢复关闭状态，再从搜索结果恢复开启，且保留其它已有字段。
#[test]
fn middle_click_setting_migrates_only_on_edit() -> Result<()> {
    const KEY: &str = "Comfy.Node.MiddleClickRerouteNode";
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.json");
    let mut saved = json!({"Comfy.Graph.ZoomSpeed":1.35, "future.extension":42});
    fs::write(&path, serde_json::to_vec(&saved)?)?;
    for (before, query) in [(true, KEY), (false, "中键")] {
        let (ctx, mut app) = setup();
        let original = app.doc.clone();
        app.load_preferences(&ctx, &path);
        assert_eq!(Navigation::read(&ctx).middle_reroute, before);
        assert_eq!(Navigation::read(&ctx).wheel, 1.35);
        app.save_preferences(&ctx);
        assert_eq!(serde_json::from_slice::<Value>(&fs::read(&path)?)?, saved);

        app.shortcut_panel.begin_settings(&ctx);
        click_setting(&ctx, &mut app, "搜索设置...");
        tick(&ctx, &mut app, vec![Event::Text(query.to_owned())]);
        click_setting(&ctx, &mut app, "中键点击端口添加转接节点");
        assert_eq!(Navigation::read(&ctx).middle_reroute, !before);
        app.save_preferences(&ctx);
        saved[KEY] = json!(!before);
        assert_eq!(serde_json::from_slice::<Value>(&fs::read(&path)?)?, saved);
        assert_eq!(app.doc, original);
        assert!(app.undo.is_empty());
    }
    let (ctx, mut app) = setup();
    app.load_preferences(&ctx, &path);
    assert!(Navigation::read(&ctx).middle_reroute);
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
        r#"{"Comfy.Node.MiddleClickRerouteNode":0}"#,
        r#"{"Comfy.Canvas.NavigationMode":"unknown"}"#,
        r#"{"Comfy.Canvas.LeftMouseClickBehavior":"drag"}"#,
        r#"{"Comfy.Canvas.MouseWheelScroll":true}"#,
        r#"{"BetterCUI.ReverseLink":"false"}"#,
        r#"{"BetterCUI.ParkOnCtrl":1}"#,
        r#"{"Comfy.LinkRelease.Action":"other"}"#,
        r#"{"Comfy.LinkRelease.ActionShift":false}"#,
        r#"{"Comfy.NodeSuggestions.number":0}"#,
        r#"{"Comfy.NodeSuggestions.number":101}"#,
        r#"{"Comfy.NodeSuggestions.number":2.5}"#,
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
        click_setting(&ctx, &mut a, label);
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
        ..Navigation::default()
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
        click_setting(&ctx, &mut app, "搜索设置...");
        tick(&ctx, &mut app, vec![Event::Text(query.to_owned())]);
        click_setting(&ctx, &mut app, "快捷键");
        text_control(&ctx, &mut app, "打开工作流", 0.);
        click_setting(&ctx, &mut app, "画面");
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

/// 旧配置可能只有模式名。改一项进入自定义后重启，另一项仍要保持继承来的值。
#[test]
fn navigation_profile_and_custom_actions_survive_reopen() -> Result<()> {
    use navigation::{Left, Mode, Options, Wheel};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.json");
    let source = br#"{"Comfy.Canvas.NavigationMode":"standard","other":42}"#;
    fs::write(&path, source)?;
    let (ctx, mut app) = setup();
    app.load_preferences(&ctx, &path);
    let mut expected = Options::default();
    expected.preset(Mode::Standard);
    assert_eq!(Navigation::read(&ctx).controls, expected);
    app.save_preferences(&ctx);
    assert_eq!(fs::read(&path)?, source);
    app.shortcut_panel.begin_settings(&ctx);
    click_setting(&ctx, &mut app, "放大/缩小");
    expected.mode = Mode::Custom;
    expected.wheel = Wheel::Zoom;
    assert_eq!(Navigation::read(&ctx).controls, expected);
    app.save_preferences(&ctx);
    let saved: Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(saved["other"], 42);
    assert_eq!(saved[navigation::LEFT], "select");
    let (ctx, mut app) = setup();
    app.load_preferences(&ctx, &path);
    assert_eq!(Navigation::read(&ctx).controls, expected);
    app.shortcut_panel.begin_settings(&ctx);
    click_setting(&ctx, &mut app, "平移");
    expected.left = Left::Panning;
    assert_eq!(Navigation::read(&ctx).controls, expected);
    click_setting(&ctx, &mut app, "自定义");
    click_setting(&ctx, &mut app, "标准（新）");
    expected.preset(Mode::Standard);
    assert_eq!(Navigation::read(&ctx).controls, expected);
    click_setting(&ctx, &mut app, "标准（新）");
    click_setting(&ctx, &mut app, "拖动画布");
    assert_eq!(Navigation::read(&ctx).controls, Options::default());
    assert!(app.undo.is_empty());
    Ok(())
}

/// 载入冲突的旧配置时应保留用户明确选择的子项。仅打开设置不回写模式名。
#[test]
fn navigation_conflicting_saved_fields_are_custom() -> Result<()> {
    let (ctx, app) = setup();
    let baseline = Values::read(&ctx, &app.minimap);
    for source in [
        json!({"Comfy.Canvas.NavigationMode":"standard","Comfy.Canvas.MouseWheelScroll":"zoom"}),
        json!({"Comfy.Canvas.NavigationMode":"legacy","Comfy.Canvas.LeftMouseClickBehavior":"select"}),
        json!({"Comfy.Canvas.LeftMouseClickBehavior":"select"}),
    ] {
        let actual = baseline.overlay(source.as_object().unwrap())?.controls;
        assert_eq!(
            actual,
            navigation::Options {
                mode: navigation::Mode::Custom,
                left: navigation::Left::Select,
                wheel: navigation::Wheel::Zoom
            }
        );
    }
    Ok(())
}

/// 将默认值保存为显式设置会干扰旧配置的迁移。只改 Shift 时，普通松线
/// 不应写入文件；在另一个窗口改普通松线时也必须保留已有的 Shift 值。
#[test]
fn link_release_actions_are_independent_and_searchable() -> Result<()> {
    use release::{Behavior, Options};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.json");
    let mut saved = json!({"Comfy.NodeSuggestions.number":1,"other":42});
    fs::write(&path, serde_json::to_vec(&saved)?)?;
    let mut expected = Options {
        plain: Behavior::Search,
        shift: Behavior::Menu,
        count: 1,
    };
    for (query, selected, changed, key, value) in [
        (
            "Comfy.LinkRelease.ActionShift",
            "上下文菜单",
            "无操作",
            "Comfy.LinkRelease.ActionShift",
            "no action",
        ),
        (
            "释放连线",
            "搜索框",
            "上下文菜单",
            "Comfy.LinkRelease.Action",
            "context menu",
        ),
    ] {
        let (ctx, mut app) = setup();
        let original = app.doc.clone();
        assert_eq!(
            Options::read(&ctx),
            Options {
                count: 5,
                ..Options::default()
            }
        );
        app.load_preferences(&ctx, &path);
        assert_eq!(Options::read(&ctx), expected);
        app.shortcut_panel.begin_settings(&ctx);
        click_setting(&ctx, &mut app, "搜索设置...");
        tick(&ctx, &mut app, vec![Event::Text(query.to_owned())]);
        click_setting(&ctx, &mut app, selected);
        click_setting(&ctx, &mut app, changed);
        if key.ends_with("Shift") {
            expected.shift = Behavior::None;
        } else {
            expected.plain = Behavior::Menu;
        }
        assert_eq!(Options::read(&ctx), expected);
        app.save_preferences(&ctx);
        saved[key] = json!(value);
        assert_eq!(serde_json::from_slice::<Value>(&fs::read(&path)?)?, saved);
        assert_eq!(app.doc, original);
        assert!(app.undo.is_empty());
    }
    let (ctx, mut app) = setup();
    app.load_preferences(&ctx, &path);
    assert_eq!(Options::read(&ctx), expected);
    app.shortcut_panel.begin_settings(&ctx);
    click_setting(&ctx, &mut app, "搜索设置...");
    tick(
        &ctx,
        &mut app,
        vec![Event::Text("Comfy.NodeSuggestions.number".to_owned())],
    );
    text_control(&ctx, &mut app, "节点建议数量", 0.);
    Ok(())
}

#[test]
fn reverse_link_is_opt_in_and_independent_of_release_actions() -> Result<()> {
    check_link_extension(
        "BetterCUI.ReverseLink",
        "反向接线",
        "启用反向接线（Ctrl+Alt+Shift）",
        release::reverse_enabled,
        "BetterCUI.ParkOnCtrl",
        release::park_enabled,
    )
}

#[test]
fn park_on_ctrl_is_opt_in_and_independent_of_release_actions() -> Result<()> {
    check_link_extension(
        "BetterCUI.ParkOnCtrl",
        "保留线头",
        "按住 Ctrl 松线时保留线头",
        release::park_enabled,
        "BetterCUI.ReverseLink",
        release::reverse_enabled,
    )
}

/// 从旧设置升级时未配置的扩展默认关闭。让另一项始终开启，通过标签和 ID
/// 各切换一次，确认两次重开都保留彼此的状态、原版松线动作与未知项。
fn check_link_extension(
    key: &str,
    phrase: &str,
    label: &str,
    enabled: fn(&Context) -> bool,
    other_key: &str,
    other_enabled: fn(&Context) -> bool,
) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.json");
    let mut saved = json!({"Comfy.LinkRelease.ActionShift":"no action","other":42});
    saved[other_key] = json!(true);
    fs::write(&path, serde_json::to_vec(&saved)?)?;
    for (before, query) in [(false, phrase), (true, key)] {
        let (ctx, mut app) = setup();
        let original = app.doc.clone();
        assert!(!enabled(&ctx));
        app.load_preferences(&ctx, &path);
        assert_eq!(enabled(&ctx), before);
        assert!(other_enabled(&ctx));
        let actions = release::Options::read(&ctx);
        assert_eq!(actions.shift, release::Behavior::None);
        app.save_preferences(&ctx);
        assert_eq!(serde_json::from_slice::<Value>(&fs::read(&path)?)?, saved);

        app.shortcut_panel.begin_settings(&ctx);
        click_setting(&ctx, &mut app, "搜索设置...");
        tick(&ctx, &mut app, vec![Event::Text(query.to_owned())]);
        click_setting(&ctx, &mut app, label);
        assert_eq!(enabled(&ctx), !before);
        assert!(other_enabled(&ctx));
        assert_eq!(release::Options::read(&ctx), actions);
        app.save_preferences(&ctx);
        saved[key] = json!(!before);
        assert_eq!(serde_json::from_slice::<Value>(&fs::read(&path)?)?, saved);
        assert_eq!(app.doc, original);
        assert!(app.undo.is_empty());
    }
    let (ctx, mut app) = setup();
    app.load_preferences(&ctx, &path);
    assert!(!enabled(&ctx));
    assert!(other_enabled(&ctx));
    Ok(())
}

/// 原版搜索两项开关默认开启。设置只写窗口配置，不随工作流导出。
#[test]
fn picker_follow_and_preview() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("search.json");
    let (ctx, mut app) = setup();
    let original = app.doc.clone();
    app.load_preferences(&ctx, &path);
    assert!(crate::app::picker::follow(&ctx));
    assert!(crate::app::picker::preview_enabled(&ctx));
    app.shortcut_panel.begin_settings(&ctx);
    click_setting(&ctx, &mut app, "搜索设置...");
    tick(&ctx, &mut app, vec![Event::Text("节点搜索".to_owned())]);
    click_setting(&ctx, &mut app, "搜索添加后跟随光标");
    assert!(!crate::app::picker::follow(&ctx));
    assert!(crate::app::picker::preview_enabled(&ctx));
    click_setting(&ctx, &mut app, "显示搜索节点预览");
    app.save_preferences(&ctx);
    let (next, mut restored) = setup();
    restored.load_preferences(&next, &path);
    assert!(!crate::app::picker::follow(&next));
    assert!(!crate::app::picker::preview_enabled(&next));
    assert_eq!(app.doc, original);
    assert!(app.undo.is_empty());
    Ok(())
}
