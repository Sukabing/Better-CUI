//! 从真实快捷键入口驱动画布。浏览器只接收内置合成图，实图验证不写磁盘、
//! 不查询后端、不记录节点字段或文件名。
use super::*;

fn keys(k: Key, mods: Modifiers) -> Vec<Input> {
    let key = |pressed| Input::Key {
        key: k,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: mods,
    };
    vec![Input::ModifiersChanged(mods), key(true), key(false)]
}

fn camera(a: &App) -> [f32; 3] {
    let p = a.canvas.world(a.canvas.center);
    [p.x, p.y, a.canvas.zoom]
}

#[test]
fn camera_frame_matrix() -> Result<()> {
    let mut cpu = crate::native::Cpu::new();
    #[cfg(all(windows, feature = "metrics"))]
    let mut meter = crate::metrics::Meter::new()?;
    let mut cases = vec![];
    let mut time = 0.;
    for (kind, ids, points) in [
        ("all", vec![], vec![]),
        ("one", vec![0], vec![]),
        ("two", vec![0, 2], vec![]),
        ("wide", vec![0, 5], vec![]),
        ("point", vec![], vec![2]),
        ("mixed", vec![2], vec![1, 2]),
        ("legacy", vec![6], vec![]),
        ("group", vec![], vec![]),
        ("sidebar", vec![1, 4], vec![]),
    ] {
        let mut doc = parse(include_str!("../../examples/reroutes.json"))?;
        if kind == "group" {
            doc["groups"] = json!([{"id":1,"title":"test","bounding":[-150.,-170.,950.,500.],"color":"#334455","font_size":24,"flags":{}}]);
        }
        let mut a = App::new(doc.clone(), None, String::new());
        a.inspector = kind == "sidebar";
        a.canvas.selected = ids.clone();
        a.canvas.points = points.iter().copied().collect();
        for _ in 0..3 {
            time += 0.1;
            cpu.camera_frame(&mut a, time, vec![]);
        }
        if kind == "group" {
            let p = point(&a, -40., -154.);
            for pressed in [true, false] {
                time += 0.1;
                cpu.camera_frame(
                    &mut a,
                    time,
                    vec![
                        Input::PointerMoved(p),
                        Input::PointerButton {
                            pos: p,
                            pressed,
                            button: PointerButton::Primary,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
            assert_eq!(a.canvas.group_selection(), Some(0));
        }
        a.canvas.zoom = if kind == "point" { 2.8 } else { 0.47 };
        a.canvas.offset = vec2(75., -150.);
        let before = camera(&a);
        let size = a.canvas.viewport.size();
        let mut trace = vec![];
        time += 1.;
        let start = time;
        for ms in [0, 35, 87, 140, 175, 220, 275, 315, 350, 410] {
            let events = if ms == 0 {
                keys(Key::Period, Modifiers::NONE)
            } else {
                vec![]
            };
            // 后续用例复用同一个 egui Context，从最后一帧继续推进时钟。
            time = start + ms as f64 / 1000.;
            cpu.camera_frame(&mut a, time, events);
            trace.push(camera(&a));
            #[cfg(all(windows, feature = "metrics"))]
            meter.sample()?;
        }
        assert_ne!(before, trace[8], "{kind}");
        assert_eq!(trace[8], trace[9], "{kind}");
        assert_eq!(a.doc, doc);
        assert!(a.undo.is_empty());
        assert_eq!(a.canvas.selected, ids);
        let nodes: Vec<_> = ids.iter().map(|&i| doc["nodes"][i]["id"].clone()).collect();
        cases.push(json!({"kind":kind,"nodes":nodes,"points":points,"doc":doc,
            "viewport":[size.x,size.y],"start":before,"trace":trace}));
    }
    #[cfg(all(windows, feature = "metrics"))]
    meter.report()?;
    if let Some(path) = std::env::var_os("BETTER_CUI_FRAME_TRACE") {
        let path = PathBuf::from(path);
        ensure!(!path.exists(), "已存在的回放文件");
        std::fs::write(path, serde_json::to_vec(&cases)?)?;
    }
    println!(
        "camera_frame_matrix cases={} frames={} undo=0",
        cases.len(),
        cases.len() * 10
    );
    Ok(())
}

#[test]
fn camera_keyboard_clamps_interrupt_and_menu() {
    let (ctx, mut a) = setup();
    a.canvas.zoom = 1.;
    let before = camera(&a);
    tick(&ctx, &mut a, keys(Key::Equals, Modifiers::ALT));
    assert!((a.canvas.zoom - 1.1).abs() < 1e-6);
    tick(&ctx, &mut a, keys(Key::Minus, Modifiers::ALT));
    assert_eq!(a.canvas.zoom, 1.);
    for (x, y) in before.into_iter().zip(camera(&a)) {
        assert!((x - y).abs() < 0.001);
    }
    a.canvas.zoom = 9.99;
    tick(
        &ctx,
        &mut a,
        keys(Key::Plus, Modifiers::ALT | Modifiers::SHIFT),
    );
    assert_eq!(a.canvas.zoom, 10.);
    a.canvas.selected = vec![0];
    tick(&ctx, &mut a, keys(Key::Period, Modifiers::NONE));
    for _ in 0..6 {
        tick(&ctx, &mut a, vec![]);
    }
    assert!(a.canvas.zoom < 10. && a.canvas.zoom > 2.);
    tick(&ctx, &mut a, keys(Key::Minus, Modifiers::ALT));
    let stopped = camera(&a);
    for _ in 0..25 {
        tick(&ctx, &mut a, vec![]);
    }
    assert_eq!(camera(&a), stopped);
    let label = format!("{:.0}%", a.canvas.zoom * 100.);
    let button = text_control(&ctx, &mut a, &label, 0.);
    gesture(&ctx, &mut a, button, button);
    let item = text_control(&ctx, &mut a, "适应选区或整图", 0.);
    gesture(&ctx, &mut a, item, item);
    for _ in 0..28 {
        tick(&ctx, &mut a, vec![]);
    }
    let target = crate::canvas::bounds(&a.doc["nodes"][0]).center();
    assert!(target.distance(a.canvas.world(a.canvas.center)) < 0.01);
    tick(&ctx, &mut a, keys(Key::F, Modifiers::NONE));
    assert!(a.canvas.zoom <= 1.35);
    assert_eq!(a.doc, a.saved);
    assert!(a.undo.is_empty());
}

#[test]
fn camera_local_scopes() -> Result<()> {
    let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let (mut files, mut scopes) = (0, 0);
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if !path
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&path)?;
        let mut a = App::new(doc.clone(), None, String::new());
        let ctx = Context::default();
        files += 1;
        for sub in std::iter::once(None).chain((0..subgraphs(&doc).len()).map(Some)) {
            a.navigate(sub);
            let nodes = list(&graph(&doc, sub)["nodes"]);
            if nodes.is_empty() {
                continue;
            }
            let idx = nodes.len() / 2;
            tick(&ctx, &mut a, vec![]);
            a.canvas.selected = vec![idx];
            tick(&ctx, &mut a, keys(Key::Period, Modifiers::NONE));
            let raw = RawInput {
                time: Some(ctx.input(|i| i.time) + 0.42),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
                ..Default::default()
            };
            ctx.run_ui(raw, |ui| a.ui(ui)).textures_delta.clear();
            let rect = a.geometry.as_ref().unwrap().rects[idx];
            ensure!(
                a.canvas.world(a.canvas.center).distance(rect.center()) < 0.1
                    && a.canvas.zoom.is_finite(),
                "实际画布未对准目标"
            );
            ensure!(
                a.canvas.selected == [idx] && a.undo.is_empty() && a.doc == doc,
                "实图状态发生变化"
            );
            scopes += 1;
        }
    }
    println!("camera_local files={files} scopes={scopes} submitted=0 written=0");
    Ok(())
}
