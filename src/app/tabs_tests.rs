//! 标签页通过实际输入、落盘重开、后台回执和真实任务验证，避免只测标题栏。
use super::*;
use egui::{Context, Modifiers};

fn setup() -> Result<App> {
    Ok(App::new(parse(crate::SAMPLE)?, None, String::new()))
}

#[test]
fn tabs_history_camera_and_save_protection() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let first = tmp.path().join("甲.json");
    let other = tmp.path().join("乙.json");
    let doc = parse(include_str!("../../examples/subgraph.json"))?;
    save(&doc, &first)?;
    save(&parse(crate::BATCH)?, &other)?;
    let mut app = App::new(doc.clone(), Some(first.clone()), String::new());
    app.navigate(Some(0));
    app.canvas.fit = false;
    app.canvas.zoom = 1.25;
    app.canvas.offset = vec2(75., -80.);
    app.canvas.selected = vec![0];
    app.inspector = true;
    app.checkpoint();
    app.edit()["nodes"][0]["title"] = json!("未保存修改");
    let edited = app.doc.clone();
    app.open(Some(other.clone()))?;
    assert_eq!(app.tab_count(), 2);
    assert!(app.sub.is_none() && app.undo.is_empty() && !app.inspector);
    assert!(app.write_document(&first).is_err());
    assert!(load(&first)? == doc);
    let saved_other = app.doc.clone();
    app.checkpoint();
    app.edit()["nodes"][0]["title"] = json!("独立历史");
    app.history(false);
    assert!(app.doc == saved_other);
    app.open(Some(tmp.path().join(".").join("甲.json")))?;
    assert_eq!(app.tab_count(), 2);
    assert_eq!(app.sub, Some(0));
    assert!(app.inspector && app.doc == edited);
    assert_eq!(app.canvas.zoom, 1.25);
    assert_eq!(app.canvas.offset, vec2(75., -80.));
    assert_eq!(app.canvas.selected, [0]);
    app.history(false);
    assert!(app.doc == doc);
    app.history(true);
    app.write_document(&first)?;
    assert!(load(&first)? == edited && load(&other)? == saved_other);
    app.activate(1)?;
    app.history(true);
    assert_eq!(app.g()["nodes"][0]["title"], "独立历史");
    Ok(())
}

#[test]
fn tabs_background_callbacks_and_reopening() -> Result<()> {
    let mut app = setup()?;
    let ctx = Context::default();
    app.serial = 1;
    app.runs.insert(1, "job-one".into());
    app.tabs.bind(1);
    app.open(None)?;
    app.serial = 2;
    app.runs.insert(2, "job-two".into());
    app.tabs.bind(2);
    for (seq, msg) in [(2, "B"), (1, "A")] {
        app.run_event(&ctx, seq, Event::Started(seq + 300));
        app.run_event(&ctx, seq, Event::Text("6".into(), msg.into()));
        app.run_event(
            &ctx,
            seq,
            Event::Overall(Some(crate::backend::overall::Snapshot {
                done: seq as usize,
                total: 4,
            })),
        );
        app.run_event(
            &ctx,
            seq,
            Event::Progress("6".into(), seq as f32 * 0.25, None),
        );
    }
    assert_eq!(app.gallery.text["6"], "B");
    assert_eq!(app.progress, 0.5);
    assert_eq!(app.overall.unwrap().percent(), 50);
    app.activate(0)?;
    assert_eq!(app.gallery.text["6"], "A");
    assert_eq!(app.progress, 0.25);
    assert_eq!(app.overall.unwrap().percent(), 25);
    app.close_current();
    assert_eq!(app.tab_count(), 1);
    assert_eq!(app.gallery.text["6"], "B");
    app.open(None)?;
    app.run_event(&ctx, 1, Event::Text("6".into(), "late".into()));
    app.run_event(&ctx, 1, Event::Finished("A done".into()));
    app.run_event(&ctx, 2, Event::Finished("B done".into()));
    assert!(!app.working() && app.gallery.text.is_empty());
    assert_eq!(app.status, "工作流已打开");
    app.activate(0)?;
    assert_eq!(app.status, "B done");
    assert!(app.overall.is_none());
    app.close_current();
    app.close_current();
    assert_eq!(app.tab_count(), 1);
    assert!(list(&app.doc["nodes"]).is_empty());
    Ok(())
}

/// 插队后按服务端开始时间接管。过期的完成、失败或重复包都不能清空当前进度。
#[test]
fn overall_follows_actual_execution_order() -> Result<()> {
    let mut app = setup()?;
    let ctx = Context::default();
    let count = |done| Event::Overall(Some(crate::backend::overall::Snapshot { done, total: 4 }));
    for seq in 1..=3 {
        app.runs.insert(seq, format!("id-{seq}"));
        app.tabs.bind(seq);
    }
    app.run_event(&ctx, 3, Event::Started(100));
    app.run_event(&ctx, 3, count(3));
    app.run_event(&ctx, 2, Event::Started(200));
    assert!(app.overall.is_none());
    assert_eq!(app.progress_scope(), "全图");
    app.run_event(
        &ctx,
        2,
        Event::Branch(["6".to_string()].into_iter().collect()),
    );
    app.run_event(&ctx, 2, count(1));
    assert_eq!(app.progress_scope(), "分支");
    app.run_event(&ctx, 2, Event::Progress("6".into(), 0.75, None));
    app.event(&ctx, Event::Error("上传失败".into()));
    app.run_event(&ctx, 3, count(4));
    app.run_event(&ctx, 3, Event::Overall(None));
    app.run_event(&ctx, 3, Event::Finished("late".into()));
    app.run_event(&ctx, 1, Event::Error("canceled".into()));
    assert_eq!(app.overall.unwrap().percent(), 25);
    assert_eq!(app.progress, 0.75);
    app.run_event(&ctx, 2, Event::Overall(None));
    assert!(app.overall.is_none() && app.active.is_empty());
    assert_eq!(app.progress, 0.);
    app.run_event(&ctx, 2, Event::Finished("done".into()));
    app.run_event(&ctx, 2, count(4));
    assert!(app.overall.is_none());
    Ok(())
}

#[test]
fn tabs_clear_all_caches_while_retaining_seeds_and_text() -> Result<()> {
    let mut app = setup()?;
    let ctx = Context::default();
    for id in 1..=3 {
        if id > 1 {
            app.open(None)?;
        }
        app.gallery.seeds.insert(("".into(), "6".into()), id);
        app.gallery.text.insert("6".into(), format!("文本{id}"));
        app.gallery
            .input(&ctx, "img", egui::ColorImage::filled([16, 16], C::BLUE));
    }
    app.clear_previews()?;
    for i in 0..3 {
        app.activate(i)?;
        assert!(app.gallery.nodes.is_empty());
        assert_eq!(app.gallery.text["6"], format!("文本{}", i + 1));
        assert_eq!(app.gallery.seeds[&("".into(), "6".into())], (i + 1) as i64);
    }
    Ok(())
}

#[test]
fn tabs_shortcuts_and_pointer() -> Result<()> {
    let ctx = Context::default();
    let mut app = setup()?;
    let doc = app.doc.clone();
    // 两次相邻的 Tab 必须发出松开事件，否则 egui 会把第二次视为长按重复。
    let key = |a: &mut App, k, mods| {
        for pressed in [true, false] {
            super::tests::tick(
                &ctx,
                a,
                vec![
                    egui::Event::ModifiersChanged(if pressed { mods } else { Modifiers::NONE }),
                    egui::Event::Key {
                        key: k,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: mods,
                    },
                ],
            );
        }
    };
    key(&mut app, Key::N, Modifiers::COMMAND);
    assert!(app.tab_count() == 2 && list(&app.doc["nodes"]).is_empty());
    key(&mut app, Key::Tab, Modifiers::COMMAND);
    assert!(app.doc == doc);
    key(&mut app, Key::Tab, Modifiers::COMMAND | Modifiers::SHIFT);
    assert!(list(&app.doc["nodes"]).is_empty());
    // 通过真实指针命中首个标签，确认下方画布不会被点击穿透。
    super::tests::gesture(&ctx, &mut app, egui::pos2(77., 66.), egui::pos2(77., 66.));
    assert!(app.doc == doc && app.canvas.selected.is_empty());
    key(&mut app, Key::W, Modifiers::COMMAND);
    assert!(app.tab_count() == 1 && list(&app.doc["nodes"]).is_empty());
    app.busy = true;
    key(&mut app, Key::N, Modifiers::COMMAND);
    assert_eq!(app.tab_count(), 1);
    Ok(())
}

/// 用实际绘制文字定位标签和菜单项。避免绑定到某个字体宽度，也能发现
/// 溢出滚动后命中区域与画面错位、弹出菜单被下一帧意外关闭等问题。
fn tab_label(ctx: &Context, app: &mut App, label: &str) -> Pos2 {
    let mut frame = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            ..Default::default()
        },
        |ui| app.ui(ui),
    );
    frame.textures_delta.clear();
    frame
        .shapes
        .iter()
        .find_map(|shape| {
            if let egui::Shape::Text(text) = &shape.shape
                && text.galley.text() == label
            {
                let p = text.pos + text.galley.size() * 0.5;
                return shape.clip_rect.contains(p).then_some(p);
            }
            None
        })
        .unwrap_or_else(|| panic!("未找到可见控件 {label}"))
}

fn tab_click(ctx: &Context, app: &mut App, pos: Pos2, button: egui::PointerButton) {
    for pressed in [true, false] {
        super::tests::tick(
            ctx,
            app,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
    super::tests::tick(ctx, app, vec![]);
}

#[test]
fn tabs_drag_keeps_background_run_and_active_history() -> Result<()> {
    let ctx = Context::default();
    let mut app = setup()?;
    app.serial = 1;
    app.runs.insert(1, "test".into());
    app.tabs.bind(1);
    app.open(None)?;
    app.open(None)?;
    app.checkpoint();
    app.edit()["extra"]["test"] = json!(42);
    let active = app.doc.clone();
    super::tests::tick(&ctx, &mut app, vec![]);

    // 把执行中的后台页拖到最后。原版也会选中被拖动的页，修改和撤销栈仍留在旧页。
    let first = tab_label(&ctx, &mut app, "●  工作流 1");
    let third = tab_label(&ctx, &mut app, "工作流 3 *");
    super::tests::gesture(&ctx, &mut app, first, third);
    assert_eq!(app.tabs.id(), 1);
    app.activate(1)?;
    assert_eq!(app.tabs.id(), 3);
    assert!(app.doc == active && app.undo.len() == 1);
    app.run_event(&ctx, 1, Event::Text("6".into(), "结果".into()));
    assert!(app.gallery.text.is_empty());
    app.activate(2)?;
    assert_eq!(app.tabs.id(), 1);
    assert_eq!(app.gallery.text["6"], "结果");
    app.run_event(&ctx, 1, Event::Finished("完成".into()));

    // 再将当前页向左拖过两个标签。按下到释放之间不能通过切换页面来实现排序。
    let last = tab_label(&ctx, &mut app, "工作流 1");
    let first = tab_label(&ctx, &mut app, "工作流 2");
    super::tests::gesture(&ctx, &mut app, last, first);
    assert_eq!(app.tabs.id(), 1);
    app.activate(0)?;
    assert_eq!(app.tabs.id(), 1);
    app.activate(2)?;
    assert_eq!(app.tabs.id(), 3);
    app.history(false);
    assert_eq!(app.doc, app.saved);
    Ok(())
}

#[test]
fn tabs_menu_closes_relative_to_clicked_tab() -> Result<()> {
    for (action, expected) in [
        ("关闭标签页", vec![1, 3]),
        ("关闭左侧标签页", vec![2, 3]),
        ("关闭右侧标签页", vec![1, 2]),
        ("关闭其他标签页", vec![2]),
    ] {
        let ctx = Context::default();
        let mut app = setup()?;
        app.open(None)?;
        app.open(None)?;
        super::tests::tick(&ctx, &mut app, vec![]);
        let anchor = tab_label(&ctx, &mut app, "工作流 2");
        tab_click(&ctx, &mut app, anchor, egui::PointerButton::Secondary);
        assert_eq!(app.tabs.id(), 3);
        let item = tab_label(&ctx, &mut app, action);
        tab_click(&ctx, &mut app, item, egui::PointerButton::Primary);
        assert_eq!(app.tab_count(), expected.len(), "{action}");
        for (i, id) in expected.into_iter().enumerate() {
            app.activate(i)?;
            assert_eq!(app.tabs.id(), id, "{action}");
        }
    }
    Ok(())
}

#[test]
fn tabs_wheel_scrolls_strip_without_zooming_canvas() -> Result<()> {
    let ctx = Context::default();
    let mut app = setup()?;
    for _ in 0..24 {
        app.open(None)?;
    }
    app.activate(0)?;
    for _ in 0..4 {
        super::tests::tick(&ctx, &mut app, vec![]);
    }
    let before = tab_label(&ctx, &mut app, "工作流 6");
    let zoom = app.canvas.zoom;
    super::tests::tick(
        &ctx,
        &mut app,
        vec![
            egui::Event::PointerMoved(before),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: vec2(0., -2.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    for _ in 0..20 {
        super::tests::tick(&ctx, &mut app, vec![]);
    }
    let after = tab_label(&ctx, &mut app, "工作流 6");
    assert!(after.x < before.x - 1.);
    assert_eq!(app.tabs.id(), 1);
    assert_eq!(app.canvas.zoom, zoom);
    tab_click(&ctx, &mut app, after, egui::PointerButton::Middle);
    assert_eq!(app.tab_count(), 24);
    app.activate(5)?;
    assert_eq!(app.tabs.id(), 7);
    Ok(())
}

#[test]
fn tabs_load_errors_leave_unsaved_graph_intact() -> Result<()> {
    let mut app = setup()?;
    app.checkpoint();
    app.edit()["nodes"][0]["title"] = json!("未保存");
    let before = app.doc.clone();
    let tmp = tempfile::tempdir()?;
    let bad = tmp.path().join("bad.json");
    std::fs::write(&bad, b"{invalid")?;
    assert!(app.open(Some(bad.clone())).is_err());
    assert!(app.doc == before && app.tab_count() == 1);
    let good = tmp.path().join("good.json");
    save(&parse(crate::BATCH)?, &good)?;
    app.open_files(vec![bad, good.clone(), good]);
    assert_eq!(app.tab_count(), 2);
    assert!(app.status.contains("1 份"));
    app.activate(0)?;
    assert!(app.doc == before && app.undo.len() == 1);
    Ok(())
}

#[test]
#[ignore = "在项目隔离后端提交四图合成示例，收到入队回执即切页"]
fn tabs_queued_roundtrip() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base == "http://127.0.0.1:18189", "需要独立的测试服务");
    let ctx = Context::default();
    let mut app = App::new(parse(crate::BATCH)?, None, base);
    app.start(true);
    while app.busy {
        let e = app.rx.recv_timeout(Duration::from_secs(20))?;
        app.event(&ctx, e);
    }
    ensure!(app.working(), "提交失败");
    app.open(None)?;
    let current = app.doc.clone();
    while app.working() {
        let e = app.rx.recv_timeout(Duration::from_secs(20))?;
        app.event(&ctx, e);
    }
    assert!(app.doc == current && app.gallery.nodes.is_empty());
    app.activate(0)?;
    assert_eq!(app.gallery.nodes["6"].len(), 4);
    assert_eq!(app.tab_count(), 2);
    println!("tabs_queued images=4 background=match active=untouched");
    Ok(())
}

/// 仅内存操作。测试目录来自显式环境变量，不上传、更改或打印用户的工作流。
#[test]
fn tabs_local_history_isolation() -> Result<()> {
    let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let mut paths = vec![];
    for file in std::fs::read_dir(folder)? {
        let path = file?.path();
        if path.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            paths.push(path);
        }
    }
    paths.sort();
    let Some(first) = paths.first() else {
        return Ok(());
    };
    let mut app = App::new(load(first)?, Some(first.clone()), String::new());
    for (i, path) in paths.iter().enumerate() {
        app.open(Some(path.clone()))?;
        app.checkpoint();
        app.edit()["tabs_test_marker"] = json!(i);
        app.canvas.fit = false;
        app.canvas.offset = vec2(i as f32, -100.);
    }
    assert_eq!(app.tab_count(), paths.len());
    for (i, path) in paths.iter().enumerate().rev() {
        app.activate(i)?;
        assert_eq!(app.doc["tabs_test_marker"], i);
        assert_eq!(app.canvas.offset, vec2(i as f32, -100.));
        app.history(false);
        assert!(app.doc == load(path)?);
        app.history(true);
        assert_eq!(app.doc["tabs_test_marker"], i);
    }
    println!(
        "tabs_local pages={} camera=match undo=match redo=match",
        paths.len()
    );
    Ok(())
}

/// 最小 RIFF/EXIF 即可验证拖放分流。无像素块，误进播放器会直接出错。
#[test]
fn tabs_drop_webp_workflow() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("graph.WEBP");
    let mut exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x0f\x01\x02\0".to_vec();
    let payload = format!("workflow:{}\0", crate::SAMPLE);
    exif.extend((payload.len() as u32).to_le_bytes());
    exif.extend([26, 0, 0, 0, 0, 0, 0, 0]);
    exif.extend(payload.as_bytes());
    let mut riff = b"RIFF\0\0\0\0WEBPEXIF".to_vec();
    riff.extend((exif.len() as u32).to_le_bytes());
    riff.extend(exif);
    if riff.len() % 2 == 1 {
        riff.push(0)
    }
    let size = (riff.len() - 8) as u32;
    riff[4..8].copy_from_slice(&size.to_le_bytes());
    std::fs::write(&path, &riff)?;
    let mut app = setup()?;
    app.open_files(vec![path.clone(), path.clone()]);
    assert_eq!(app.tab_count(), 2);
    assert!(!app.busy && app.doc == parse(crate::SAMPLE)?);
    assert!(std::fs::read(path)? == riff);
    Ok(())
}
