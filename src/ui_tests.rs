//! 使用与窗口相同的 RawInput 路径模拟按下、拖动、释放。相比直接调用编辑方法，
//! 这能捕捉命中坐标、快捷键冲突、拖动历史错误和面板遮挡等回归。
use super::*;
use egui::{Context, Event as Input, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

#[path = "ui_tests/vhs.rs"]
mod vhs;

pub(super) fn tick(ctx: &Context, a: &mut App, events: Vec<Input>) {
    let raw = RawInput {
        events,
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
        ..Default::default()
    };
    // 事件测试有意跳过绘制，不能将未消费的纹理交给 egui 的析构检查。
    ctx.run_ui(raw, |ui| a.ui(ui)).textures_delta.clear();
}
fn setup() -> (Context, App) {
    let ctx = Context::default();
    let mut app = App::new(parse(crate::SAMPLE).unwrap(), None, String::new());
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    (ctx, app)
}
fn point(a: &App, x: f32, y: f32) -> Pos2 {
    pos2(x, y) * a.canvas.zoom + a.canvas.offset
}
pub(super) fn gesture(ctx: &Context, a: &mut App, start: Pos2, end: Pos2) {
    // 上一帧可能已有按住的 Shift、Alt 或 Ctrl。真实的鼠标事件携带当下的
    // 修饰键快照，不能在合成按下和松开时一律伪造成无修饰键。
    let button = |pos, pressed| Input::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: ctx.input(|i| i.modifiers),
    };
    tick(
        ctx,
        a,
        vec![Input::PointerMoved(start), button(start, true)],
    );
    if start != end {
        tick(ctx, a, vec![Input::PointerMoved(end)]);
    }
    tick(ctx, a, vec![button(end, false)]);
    tick(ctx, a, vec![]);
}
#[path = "ui_tests/branch.rs"]
mod branch;

#[test]
#[ignore = "由 scripts/compat/branch_reference.py 提供隔离目录和原版操作表"]
fn branch_reference() -> Result<()> {
    branch::replay()
}

#[path = "ui_tests/camera.rs"]
mod camera;
#[path = "ui_tests/clone.rs"]
mod clone;

#[test]
fn pointer_select_drag_undo_and_redo() {
    let (ctx, mut app) = setup();
    let pos = point(&app, 75., -15.);
    gesture(&ctx, &mut app, pos, pos + vec2(45., 30.));
    assert_eq!(app.canvas.selected, [0]);
    let after = app.doc.clone();
    assert_ne!(after, app.saved);
    app.history(false);
    assert_eq!(app.doc, app.saved);
    app.history(true);
    assert_eq!(app.doc, after);
}
#[test]
fn pointer_rewire_and_open_widget() {
    let (ctx, mut app) = setup();
    let src = point(&app, 222., 232.);
    let dst = point(&app, 628., 155.);
    gesture(&ctx, &mut app, src, dst);
    assert_eq!(app.doc["nodes"][4]["inputs"][0]["link"], 6);
    let row = point(&app, 90., 37.);
    gesture(&ctx, &mut app, row, row);
    assert!(matches!(app.widget, Some((0, 0, _))));
}
/// 在真实 UI 路径排空事件。按墙钟时间限制单次执行，避免共享后端
/// 排队时的慢帧让 UI 绘制次数成为隐含的超时策略。
pub(super) fn wait_for_preview(ctx: &Context, app: &mut App) {
    let until = std::time::Instant::now() + Duration::from_secs(45);
    while app.working() {
        tick(ctx, app, vec![]);
        if !app.working() {
            break;
        }
        assert!(
            std::time::Instant::now() < until,
            "等待预览超时 · {}",
            app.status
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(app.status.starts_with("完成"), "{}", app.status);
}

#[test]
#[ignore = "要显式指定隔离后端"]
fn asynchronous_run_and_preview() {
    let (ctx, mut app) = setup();
    app.base = std::env::var("BETTER_CUI_TEST_SERVER").unwrap();
    assert!(app.base.starts_with("http://127.0.0.1:"));
    app.start(true);
    wait_for_preview(&ctx, &mut app);
    assert_eq!(app.gallery.nodes["6"][0].thumb.resolution(), [768, 512]);
}

#[test]
fn group_drag_undo_keeps_other_nodes_in_place() {
    let (ctx, mut app) = setup();
    app.canvas.selected = vec![0, 1];
    app.action(Action::GroupNew(Default::default())).unwrap();
    app.group_edit = None;
    let before = app.doc.clone();
    let start = point(&app, 50., -68.);
    gesture(&ctx, &mut app, start, start + vec2(24., 24.));
    assert_ne!(app.doc["groups"], before["groups"]);
    assert_ne!(app.doc["nodes"][0]["pos"], before["nodes"][0]["pos"]);
    assert_ne!(app.doc["nodes"][1]["pos"], before["nodes"][1]["pos"]);
    assert_eq!(app.doc["nodes"][2], before["nodes"][2]);
    app.history(false);
    assert_eq!(app.doc, before);
}

/// 独立运行在开发者指定的隔离服务，确保真实批次逐帧导出后仍可从 PNG 重开。
#[test]
#[ignore = "需要本机隔离后端"]
fn batch_roundtrip_and_keyboard() {
    let ctx = Context::default();
    let base = std::env::var("BETTER_CUI_TEST_SERVER").unwrap();
    assert!(base.starts_with("http://127.0.0.1:"));
    let mut app = App::new(parse(crate::BATCH).unwrap(), None, base);
    app.start(true);
    wait_for_preview(&ctx, &mut app);
    let frames = &app.gallery.nodes["6"];
    assert_eq!(frames.len(), 4);
    let dir = tempfile::tempdir().unwrap();
    let mut colors = vec![];
    for (i, frame) in frames.iter().enumerate() {
        let file = dir.path().join(format!("{i}.png"));
        frame.original.as_ref().unwrap().save(&file).unwrap();
        assert_eq!(load(&file).unwrap(), app.doc);
        colors.push(image::open(&file).unwrap().into_rgb8().get_pixel(0, 511).0);
    }
    assert_ne!(colors[0], colors[2]);
    for i in [0, 2] {
        for (x, y) in colors[i].into_iter().zip(colors[i + 1]) {
            assert!((254..=256).contains(&(x as u16 + y as u16)));
        }
    }
    // 节点右下角是第 4 张。先在节点内展开，再进入查看器，按右键回绕至第 1 张。
    let pos = point(&app, 2200., 375.);
    gesture(&ctx, &mut app, pos, pos);
    assert_eq!(app.gallery.focused("6"), Some(3));
    assert!(!app.gallery.opened);
    let center = point(&app, 2095., 290.);
    gesture(&ctx, &mut app, center, center);
    assert!(app.gallery.opened);
    let press = |key| Input::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let corner =
        |a: &mut App| a.take_blit().unwrap().image.pixels()[511 * 768].to_array()[..3].to_vec();
    assert_eq!(corner(&mut app), colors[3]);
    tick(&ctx, &mut app, vec![press(Key::ArrowRight)]);
    assert_eq!(corner(&mut app), colors[0]);
    tick(&ctx, &mut app, vec![press(Key::Delete)]);
    assert_eq!(app.doc, app.saved);
    tick(&ctx, &mut app, vec![press(Key::Escape)]);
    assert!(!app.gallery.opened);
}

#[test]
#[ignore = "需要本机隔离后端"]
fn text_output_does_not_modify_document() {
    let base = std::env::var("BETTER_CUI_TEST_SERVER").unwrap();
    assert!(base.starts_with("http://127.0.0.1:"));
    let catalog = backend::catalog(&base).unwrap();
    let mut doc = json!({"version":0.4,"nodes":[],"links":[]});
    let message = "文本输出测试，第一行\n第二行";
    for (class, at) in [("PrimitiveString", [0., 0.]), ("PreviewAny", [450., 0.])] {
        let n = prompt::create(class, &catalog[class], at);
        insert(&mut doc, n).unwrap();
    }
    doc["nodes"][0]["widgets_values"][0] = json!(message);
    connect(&mut doc, (0, 0), (1, 0)).unwrap();
    let ctx = Context::default();
    let mut app = App::new(doc.clone(), None, base.clone());
    let prompt = prompt::compile(&doc, &catalog).unwrap();
    let done = backend::execute(&base, &doc, &prompt, |ev| app.event(&ctx, ev)).unwrap();
    app.event(&ctx, done);
    assert_eq!(app.gallery.text["2"], message);
    tick(&ctx, &mut app, vec![]);
    assert_eq!(app.doc, doc);
}

#[test]
fn stale_packets_cannot_repopulate_a_different_document() {
    let (ctx, mut app) = setup();
    app.serial = 2;
    app.runs.extend([(1, "old".into()), (2, "new".into())]);
    app.run_event(&ctx, 1, Event::Text("1".into(), "old".into()));
    app.run_event(&ctx, 2, Event::Text("2".into(), "new".into()));
    app.run_event(&ctx, 1, Event::Text("2".into(), "late".into()));
    assert_eq!(app.gallery.text.len(), 1);
    assert_eq!(app.gallery.text["2"], "new");
    app.open(None).unwrap();
    app.run_event(&ctx, 2, Event::Text("2".into(), "late".into()));
    app.run_event(&ctx, 1, Event::Finished("old".into()));
    app.run_event(&ctx, 2, Event::Finished("old".into()));
    assert!(app.gallery.text.is_empty() && !app.working());
    assert_eq!(app.status, "工作流已打开");
}

#[test]
fn submission_failure_does_not_hide_the_running_job() {
    let (ctx, mut app) = setup();
    app.serial = 2;
    app.runs.extend([(1, "live".into()), (2, String::new())]);
    app.busy = true;
    app.submitting = Some(jobs::Batch {
        pages: vec![],
        targets: vec![],
        doc: app.doc.clone(),
        remaining: 3,
        front: false,
    });
    app.run_event(&ctx, 1, Event::Progress("6".into(), 0.2, None));
    app.run_event(&ctx, 2, Event::Error("rejected".into()));
    assert!(app.submitting.is_none() && !app.busy && app.working());
    assert_eq!(app.active, "6");
    app.run_event(&ctx, 1, Event::Text("1".into(), "ok".into()));
    assert_eq!(app.gallery.text["1"], "ok");
}

#[test]
fn acknowledged_seed_and_edit_during_submission() {
    let (ctx, mut app) = setup();
    app.catalog = json!({"K":{"input":{"required":{"seed":["INT",{"min":0,"max":100}]}}}});
    app.doc = json!({"nodes":[{"type":"K","widgets_values":[98,"increment"]}]});
    for seq in 1..=2 {
        app.runs.insert(seq, String::new());
        app.submitting = Some(jobs::Batch {
            pages: vec![],
            targets: vec![],
            doc: app.doc.clone(),
            remaining: 0,
            front: false,
        });
        if seq == 2 {
            app.doc["nodes"][0]["widgets_values"][0] = json!(42);
        }
        app.run_event(&ctx, seq, Event::Queued(seq.to_string()));
        assert_eq!(
            app.doc["nodes"][0]["widgets_values"][0],
            if seq == 1 { 99 } else { 42 }
        );
    }
}

#[test]
#[ignore = "需要本机隔离后端"]
fn consecutive_prompts_restore_history_and_batch() {
    let base = std::env::var("BETTER_CUI_TEST_SERVER").unwrap();
    assert!(base.starts_with("http://127.0.0.1:"));
    let ctx = Context::default();
    let doc = parse(crate::BATCH).unwrap();
    let mut app = App::new(doc.clone(), None, base.clone());
    app.repeats = 3;
    app.start(true);
    // 逐个消费而非一次排空，以免高速缓存命中时漏记 Queued。
    let mut ids = std::collections::BTreeSet::new();
    while app.working() {
        let e = app.rx.recv_timeout(Duration::from_secs(15)).unwrap();
        if let Event::Run(_, event) = &e
            && let Event::Queued(id) = event.as_ref()
        {
            assert!(ids.insert(id.clone()));
        }
        app.event(&ctx, e);
    }
    assert_eq!(ids.len(), 3, "{}", app.status);
    assert_eq!(app.gallery.nodes["6"].len(), 4);
    app.open(None).unwrap();
    app.path = Some("local-file.json".into());
    app.jobs.preload(&ctx, &base).unwrap();
    tick(&ctx, &mut app, vec![]);
    app.job_action(jobs::Action::Restore(ids.first().unwrap().clone()));
    while app.working() {
        let e = app.rx.recv_timeout(Duration::from_secs(15)).unwrap();
        app.event(&ctx, e);
    }
    assert!(app.status.starts_with("已恢复"), "{}", app.status);
    assert_eq!(app.doc, doc);
    assert_eq!(app.gallery.nodes["6"].len(), 4);
    assert!(app.path.is_none() && app.undo.is_empty());
    assert_eq!(app.serial, 3);
}

#[test]
#[ignore = "仅限支持按 ID 取消的本机隔离后端"]
fn cancel_second_keeps_first_output() {
    let (ctx, mut app) = setup();
    app.base = std::env::var("BETTER_CUI_TEST_SERVER").unwrap();
    assert!(app.base.starts_with("http://127.0.0.1:"));
    // 避免上一次 PNG 缓存让任务在发出取消前已完成。两个请求共用同一输入，
    // 取消的目标必须来自第二个 Queued，不能查询或中止其他进程的任务。
    app.doc["nodes"][0]["widgets_values"][3] = json!(rand::random_range(0..=0xFFFFFF));
    app.repeats = 2;
    app.start(true);
    let mut cancelled = false;
    let mut first = false;
    let mut second = None;
    while app.working() || !cancelled {
        let e = app.rx.recv_timeout(Duration::from_secs(15)).unwrap();
        if let Event::Run(seq, ev) = &e {
            match (*seq, ev.as_ref()) {
                (2, Event::Queued(id)) => second = Some(id.clone()),
                (1, Event::Finished(_)) => first = true,
                (2, Event::Finished(_)) => panic!("第二项在取消前已完成"),
                _ => {}
            }
        }
        if let Event::Notice(s) = &e {
            assert_eq!(s, "已请求取消");
            cancelled = true;
        }
        app.event(&ctx, e);
        if let Some(id) = second.take() {
            app.job_action(jobs::Action::Cancel(id));
        }
    }
    assert!(first);
    assert_eq!(app.gallery.nodes["6"][0].thumb.resolution(), [768, 512]);
}

#[test]
fn mask_input_is_modal_and_respects_image_coordinates() {
    let (ctx, mut app) = setup();
    let doc = app.doc.clone();
    app.canvas.selected = vec![0];
    app.mask = Some(Box::new(mask::Editor::new(
        image::RgbaImage::from_pixel(400, 200, image::Rgba([2, 60, 128, 255])),
        doc["nodes"][0].clone(),
        None,
    )));
    tick(&ctx, &mut app, vec![]);
    let target = app.take_blit().unwrap().target;
    gesture(
        &ctx,
        &mut app,
        target.center() - vec2(100., 0.),
        target.center() + vec2(100., 0.),
    );
    let center_alpha = |app: &App| {
        let encoded = app.mask.as_ref().unwrap().export().png().unwrap();
        image::load_from_memory(&encoded)
            .unwrap()
            .into_rgba8()
            .get_pixel(200, 100)
            .0[3]
    };
    assert_eq!(center_alpha(&app), 0);
    let key = |key| Input::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    tick(&ctx, &mut app, vec![key(Key::Delete), key(Key::M)]);
    assert_eq!(app.doc, doc);
    let blit = app.take_blit().unwrap();
    assert_eq!(blit.image.pixels()[100 * 400 + 200], C::WHITE);
    let pos = target.center();
    let right = |pressed| Input::PointerButton {
        pos,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    tick(
        &ctx,
        &mut app,
        vec![Input::PointerMoved(pos), right(true), right(false)],
    );
    assert_eq!(center_alpha(&app), 255);
    assert_eq!(app.doc, doc);
}

#[test]
#[ignore = "仅向隔离服务提交生成的 RGB 和 alpha 校验图"]
fn mask_editor_server_pixel_roundtrip() {
    let base = std::env::var("BETTER_CUI_TEST_SERVER").unwrap();
    assert!(base.starts_with("http://127.0.0.1:"));
    let ctx = Context::default();
    let doc = parse(crate::MASK).unwrap();
    let node = doc["nodes"][0].clone();
    let mut app = App::new(doc.clone(), None, base.clone());
    // 保留透明、半透明和完全不透明色阶，检测错误预乘与 MASK 方向。
    let src = image::RgbaImage::from_fn(256, 128, |x, y| {
        image::Rgba([x as u8, 2 * y as u8, 179, x as u8])
    });
    app.mask = Some(Box::new(mask::Editor::new(src.clone(), node, None)));
    tick(&ctx, &mut app, vec![]);
    let target = app.take_blit().unwrap().target;
    let at = target.center();
    gesture(&ctx, &mut app, at - vec2(35., 0.), at + vec2(52., 0.));
    // 彩绘覆盖半透明位置，遮罩中央另有完全选中的区域。重开后应可独立擦除。
    find_shortcut(&ctx, &mut app, Key::P, Modifiers::NONE);
    let color = target.min + vec2(target.width() * 0.125, target.height() * 0.5);
    gesture(&ctx, &mut app, color, color);
    let expected = image::load_from_memory(&app.mask.as_ref().unwrap().export().png().unwrap())
        .unwrap()
        .into_rgba8();
    assert_eq!(expected.get_pixel(128, 64).0, [128, 128, 179, 0]);
    assert_eq!(expected.get_pixel(32, 64).0, [255, 76, 82, 32]);
    if std::env::var("BETTER_CUI_PAINT_BROWSER").as_deref() == Ok("1") {
        // 与 paint.py 在同一张图、相同顺序独立操作。原版读取三层，Rust 从
        // 编辑器快捷键导出透明 PNG，避免两端共享测试实现而遗漏方向错误。
        for (step, (key, mods)) in [
            (Key::R, Modifiers::NONE),
            (Key::R, Modifiers::SHIFT),
            (Key::H, Modifiers::NONE),
            (Key::H, Modifiers::NONE),
            (Key::V, Modifiers::NONE),
            (Key::V, Modifiers::NONE),
        ]
        .into_iter()
        .enumerate()
        {
            find_shortcut(&ctx, &mut app, key, mods);
            let path = format!("target/pen-transform-{step}.png");
            app.mask
                .as_ref()
                .unwrap()
                .export()
                .save(std::path::Path::new(&path))
                .unwrap();
        }
        assert_eq!(mask_pixels(&app), expected);
    }
    app.mask_action(mask::Action::Apply);
    let drain = |app: &mut App| {
        while app.working() {
            let event = app.rx.recv_timeout(Duration::from_secs(20)).unwrap();
            app.event(&ctx, event);
        }
    };
    drain(&mut app);
    assert!(app.mask.is_none(), "{}", app.mask.as_ref().unwrap().notice);
    let name = mask::filename(&app.doc["nodes"][0]).to_owned();
    assert!(name.starts_with("clipspace-painted-masked-"));
    save(&app.doc, std::path::Path::new("target/compat-paint.json")).unwrap();
    for (kind, pixel) in [
        ("mask", [32, 128, 179, 32]),
        ("paint", [255, 76, 82, 255]),
        ("painted", [255, 76, 82, 255]),
    ] {
        let img = mask::fetch(&base, &name.replace("painted-masked", kind)).unwrap();
        assert_eq!(img.get_pixel(32, 64).0, pixel);
    }
    assert_eq!(
        mask::download(&base, &app.doc["nodes"][0]).unwrap(),
        expected
    );
    app.history(false);
    assert_eq!(app.doc, doc);
    assert!(
        !app.gallery
            .nodes
            .contains_key(&app.canvas.preview_key(&app.doc["nodes"][0]).unwrap())
    );
    app.history(true);
    app.start(true);
    drain(&mut app);
    assert!(app.status.starts_with("完成"), "{}", app.status);
    assert!(
        app.gallery
            .nodes
            .contains_key(&crate::gallery::input_key(&name))
    );
    let rgb = app.gallery.nodes["2"][0].thumb.resolution();
    assert_eq!(rgb, [256, 128]);
    let temp = tempfile::tempdir().unwrap();
    for (id, mask) in [("2", false), ("4", true)] {
        let path = temp.path().join(format!("{id}.png"));
        app.gallery.nodes[id][0]
            .original
            .as_ref()
            .unwrap()
            .save(&path)
            .unwrap();
        let out = image::open(&path).unwrap().into_rgb8();
        assert_eq!(out.dimensions(), expected.dimensions());
        let max = out
            .pixels()
            .zip(expected.pixels())
            .map(|(p, q)| {
                let target = if mask {
                    [255 - q.0[3]; 3]
                } else {
                    [q.0[0], q.0[1], q.0[2]]
                };
                p.0.into_iter()
                    .zip(target)
                    .map(|(a, b)| a.abs_diff(b))
                    .max()
                    .unwrap()
            })
            .max()
            .unwrap();
        println!("node={id} max_channel_error={max}");
        assert!(max <= 1, "预览节点 {id} 返回的像素偏差过大，最大偏差 {max}");
    }
    // 模拟用户重新打开已有的工作流并读取过后端目录。无需重跑图即可看到输入。
    let mut reopened = App::new(app.doc.clone(), None, base.clone());
    reopened.event(&ctx, Event::Catalog(backend::catalog(&base).unwrap()));
    for _ in 0..120 {
        tick(&ctx, &mut reopened, vec![]);
        if !reopened.gallery.nodes.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(
        reopened.gallery.nodes[&crate::gallery::input_key(&name)][0]
            .thumb
            .resolution(),
        [256, 128]
    );
    assert_eq!(reopened.serial, 0);
    // 在实际画布上点 LoadImage 的第二个按钮，同时验证新旧工作流占位行的坐标。
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    let button = point(&app, 246., 211.);
    gesture(&ctx, &mut app, button, button);
    drain(&mut app);
    let exported = app.mask.as_ref().unwrap().export();
    let path = temp.path().join("再次导出.png");
    exported.save(&path).unwrap();
    assert_eq!(mask::local(&path).unwrap(), expected);
    assert!(!app.mask.as_ref().unwrap().dirty());
    find_shortcut(&ctx, &mut app, Key::P, Modifiers::NONE);
    find_shortcut(&ctx, &mut app, Key::E, Modifiers::NONE);
    gesture(&ctx, &mut app, color, color);
    let rgba = mask_pixels(&app);
    assert_eq!(rgba.get_pixel(32, 64), src.get_pixel(32, 64));
    assert_eq!(rgba.get_pixel(128, 64).0, [128, 128, 179, 0]);
    // 可选跨端验证使用项目的隔离环境。原版读取三个实际 canvas，修改彩绘层并通过
    // 自身的保存按钮上传；Rust 重开后须能擦掉原版新增的颜色并恢复原图与原遮罩。
    if std::env::var("BETTER_CUI_PAINT_BROWSER").as_deref() == Ok("1") {
        assert_eq!(base, "http://127.0.0.1:18189");
        let status = std::process::Command::new("target/test-venv/Scripts/python.exe")
            .args(["-X", "utf8", "scripts/compat/paint.py"])
            .status()
            .unwrap();
        assert!(status.success());
        let returned =
            crate::graph::load(std::path::Path::new("target/compat-paint-return.json")).unwrap();
        let node = returned["nodes"][0].clone();
        let composite = mask::download(&base, &node).unwrap();
        app.mask = Some(Box::new(mask::Editor::open(&base, node, None).unwrap()));
        let image = mask_pixels(&app);
        assert_eq!(image.get_pixel(204, 64).0, [15, 205, 118, 204]);
        let max = image
            .as_raw()
            .iter()
            .zip(composite.as_raw())
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap();
        assert!(max <= 1, "原版彩绘合成最大通道误差 {max}");
        find_shortcut(&ctx, &mut app, Key::P, Modifiers::NONE);
        find_shortcut(&ctx, &mut app, Key::E, Modifiers::NONE);
        let p = target.min + vec2(target.width() * 204. / 256., target.height() * 0.5);
        gesture(&ctx, &mut app, p, p);
        let erased = mask_pixels(&app);
        assert_eq!(erased.get_pixel(204, 64), src.get_pixel(204, 64));
        assert_eq!(erased.get_pixel(32, 64).0, [255, 76, 82, 32]);
        println!("browser_to_rust pixels=32768 max_error={max} erase=restored");
    }
    println!("layer_png=4 pixels=32768 reopen=match erase=restored");
}

/// 走正式事件队列，避免轮询 UI 时把慢速后端误判为解码失败。
pub(super) fn drain_requests(ctx: &Context, app: &mut App) {
    while app.working() {
        let event = app.rx.recv_timeout(Duration::from_secs(40)).unwrap();
        app.event(ctx, event);
    }
}

fn media_server() -> String {
    let base = std::env::var("BETTER_CUI_TEST_SERVER").unwrap();
    assert!(base.starts_with("http://127.0.0.1:"));
    base
}

#[test]
#[ignore = "只在隔离服务上生成视频并回传同一文件"]
fn video_seek_upload_and_history() {
    let base = media_server();
    let ctx = Context::default();
    let mut app = App::new(parse(crate::VIDEO).unwrap(), None, base.clone());
    app.start(true);
    drain_requests(&ctx, &mut app);
    assert!(app.status.starts_with("完成"), "{}", app.status);
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("synthetic.mp4");
    let movie = app.gallery.nodes["13"][0].original.as_ref().unwrap();
    let info = movie.media.unwrap();
    assert!(
        info.codec == crate::media::Codec::OpenH264
            && info.video
            && (info.seconds * info.fps - 4.).abs() < 0.01
    );
    movie.save(&path).unwrap();
    tick(&ctx, &mut app, vec![]);
    let at = point(&app, 2440., 385.);
    tick(&ctx, &mut app, vec![Input::PointerMoved(at)]);
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while app.gallery.hover_frames < 2 {
        std::thread::sleep(Duration::from_millis(15));
        tick(&ctx, &mut app, vec![]);
        assert!(std::time::Instant::now() < until, "节点悬停未播放");
    }
    gesture(&ctx, &mut app, at, at);
    assert!(app.gallery.opened);
    let press = |key| Input::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    tick(&ctx, &mut app, vec![press(Key::Space)]);
    let player = app.gallery.player.as_mut().unwrap();
    assert!(!player.playing);
    // 非顺序选帧必须从关键帧重建参考，且旧的后台解码结果不能覆盖新画面。
    let mut samples = vec![];
    for i in [3, 0, 2, 1, 3] {
        let prev = player.frame.clone();
        player.seek(f64::from(i) / info.fps);
        let until = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            player.update(&ctx);
            assert!(player.error.is_empty(), "{}", player.error);
            if let Some(frame) = &player.frame
                && prev
                    .as_ref()
                    .is_none_or(|p| !std::sync::Arc::ptr_eq(p, frame))
            {
                assert_eq!(frame.resolution(), [768, 512]);
                samples.push([
                    frame[(12, 12)],
                    frame[(755, 12)],
                    frame[(12, 499)],
                    frame[(755, 499)],
                ]);
                break;
            }
            assert!(std::time::Instant::now() < until, "选帧超时");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert_eq!(samples[0], samples[4]);
    assert_eq!(
        samples
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        4
    );
    tick(&ctx, &mut app, vec![press(Key::Escape)]);
    assert!(!app.gallery.opened && app.gallery.player.is_none());
    let catalog = backend::catalog(&base).unwrap();
    let mut doc = json!({"nodes":[],"links":[],"version":0.4});
    insert(
        &mut doc,
        prompt::create("LoadVideo", &catalog["LoadVideo"], [0., 0.]),
    )
    .unwrap();
    let mut input = App::new(doc, None, base.clone());
    let event = crate::upload::media(&base, &path, None, input.doc["nodes"][0].clone()).unwrap();
    input.event(&ctx, event);
    let name = crate::upload::input_name(&input.doc["nodes"][0]).to_owned();
    assert!(name.ends_with(".mp4"));
    let mut reopened = App::new(input.doc.clone(), None, base.clone());
    reopened.doc["nodes"][0]["widgets_values"][0] = json!(format!("{name} [input]"));
    reopened.action(Action::Media(0)).unwrap();
    drain_requests(&ctx, &mut reopened);
    assert!(reopened.gallery.opened, "{}", reopened.status);
    // 使用 VHS 的历史记录字段和真实 /view。重复的路径只生成一张缩略图。
    let desc = json!({"filename":name,"type":"input","subfolder":""});
    let entry = json!({"outputs":{"7":{"gifs":[desc],"videos":[desc]}}});
    backend::results(
        &backend::http(),
        &base,
        &entry,
        Default::default(),
        &mut |e| input.event(&ctx, e),
    )
    .unwrap();
    let frames = &input.gallery.nodes["7"];
    assert_eq!(frames.len(), 1);
    let exported = temp.path().join("back.mp4");
    frames[0]
        .original
        .as_ref()
        .unwrap()
        .save(&exported)
        .unwrap();
    assert_eq!(
        std::fs::read(path).unwrap(),
        std::fs::read(exported).unwrap()
    );
}

#[test]
#[ignore = "需要隔离服务的 SaveVideo V3 元数据"]
fn save_video_dynamic_format() {
    let catalog = backend::catalog(&media_server()).unwrap();
    let meta = &catalog["SaveVideo"];
    let mut node = prompt::create("SaveVideo", meta, [0., 0.]);
    let change = |n: &mut V, index: usize, v: &str| {
        let old = prompt::names(n, meta);
        n["widgets_values"][index] = json!(v);
        crate::dynamic::rebuild(n, meta, &old).unwrap();
    };
    assert_eq!(
        prompt::names(&node, meta),
        ["filename_prefix", "format", "format.codec", "codec"]
    );
    change(&mut node, 2, "h264");
    assert_eq!(prompt::names(&node, meta)[3], "format.codec.encoding");
    change(&mut node, 3, "re-encode");
    assert_eq!(prompt::names(&node, meta)[4], "format.codec.encoding.crf");
    assert_eq!(node["widgets_values"][4], 18.0);
    change(&mut node, 1, "webm");
    assert_eq!(node["widgets_values"][2], "auto");
    assert_eq!(node["widgets_values"][3], "auto");
    assert_eq!(list(&node["widgets_values"]).len(), 4);
}

#[test]
#[ignore = "隔离后端上传单个脉冲的 WAV，回读 PreviewAudio，不启动扬声器"]
fn audio_waveform_and_export() {
    let base = media_server();
    let catalog = backend::catalog(&base).unwrap();
    let ctx = Context::default();
    let mut doc = json!({"nodes":[],"links":[],"version":0.4});
    for (i, class) in ["LoadAudio", "PreviewAudio"].into_iter().enumerate() {
        insert(
            &mut doc,
            prompt::create(class, &catalog[class], [i as f32 * 400., 0.]),
        )
        .unwrap();
    }
    connect(&mut doc, (0, 0), (1, 0)).unwrap();
    let wav = calibration();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("calibration.wav");
    std::fs::write(&path, wav).unwrap();
    let mut app = App::new(doc, None, base.clone());
    let event = crate::upload::media(&base, &path, None, app.doc["nodes"][0].clone()).unwrap();
    app.event(&ctx, event);
    app.start(true);
    drain_requests(&ctx, &mut app);
    assert!(app.status.starts_with("完成"), "{}", app.status);
    let f = &app.gallery.nodes["2"][0];
    let source = f.original.as_ref().unwrap();
    let info = source.media.unwrap();
    assert!(
        info.codec == crate::media::Codec::Symphonia
            && info.has_audio()
            && !info.video
            && (info.seconds - 1.).abs() < 0.01
    );
    assert_eq!(f.thumb.resolution(), [1024, 320]);
    let dest = temp.path().join(format!("export.{}", source.extension));
    source.save(&dest).unwrap();
    assert_eq!(
        std::fs::read(&source.path).unwrap(),
        std::fs::read(dest).unwrap()
    );
    app.gallery.open("2", 0);
    tick(&ctx, &mut app, vec![]);
    let player = app.gallery.player.as_mut().unwrap();
    player.toggle();
    player.seek(0.5);
    player.update(&ctx);
    assert_eq!(player.position(), 0.5);
    let rect = app.take_blit().unwrap().target;
    let at = rect.center() - vec2(rect.width() * 0.25, 0.);
    gesture(&ctx, &mut app, at, at);
    let blit = app.take_blit().unwrap();
    assert!((blit.playhead.unwrap() - 0.25).abs() < 0.001);
    // 单个脉冲位于中点，在波形外侧应只有背景色。
    let img = &blit.image;
    assert_ne!(img[(512, 80)], img[(256, 80)]);
}

/// 任务历史中的 WAV 不自动播放。所有实际点播放的操作都先按下静音，
/// 即使主机接着扬声器，这项回归也不需要打开音频设备。
#[test]
fn history_audio_transport_buttons() {
    let ctx = Context::default();
    let mut app = App::new(parse(crate::SAMPLE).unwrap(), None, String::new());
    let (pixels, source) = crate::media::read("result.wav", &calibration()[..]).unwrap();
    let viewer = crate::gallery::history::History::test_media(&ctx, pixels, source);
    app.jobs.viewer = Some(Box::new(viewer));
    let state = |a: &App| {
        let p = a
            .jobs
            .viewer
            .as_ref()
            .unwrap()
            .gallery
            .player
            .as_ref()
            .unwrap();
        assert!(p.error.is_empty(), "{}", p.error);
        (p.playing, p.position())
    };
    let click = |app: &mut App, label| {
        let pos = text_control(&ctx, app, label, 0.);
        gesture(&ctx, app, pos, pos);
    };
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    assert_eq!(state(&app), (false, 0.));
    click(&mut app, "静音");
    text_control(&ctx, &mut app, "开启声音", 0.);
    click(&mut app, "跳到结尾");
    assert_eq!(state(&app), (false, 1.));
    click(&mut app, "回到开头");
    assert_eq!(state(&app), (false, 0.));
    click(&mut app, "播放");
    assert!(state(&app).0);
    click(&mut app, "回到开头");
    assert!(state(&app).0);
    click(&mut app, "跳到结尾");
    assert_eq!(state(&app), (false, 1.));
}

fn calibration() -> Vec<u8> {
    // 固定一秒、单声道 8kHz，明确生成 little-endian PCM，不依赖本机媒体。
    let mut wav = b"RIFF".to_vec();
    wav.extend(16036u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1, 0, 1, 0]);
    wav.extend(8000u32.to_le_bytes());
    wav.extend(16000u32.to_le_bytes());
    wav.extend([2, 0, 16, 0]);
    wav.extend(b"data");
    wav.extend(16000u32.to_le_bytes());
    wav.resize(16044, 0);
    wav[8045] = 96;

    wav
}

#[test]
fn native_audio_seek_without_device() {
    let (_, src) = crate::media::read("input.wav", &calibration()[..]).unwrap();
    assert!(src.media.unwrap().codec == crate::media::Codec::Symphonia);
    // 实际播放器使用相同的有界通道。重采样后，半秒处的脉冲应在
    // 跳过前 250ms 后出现在第 12000 个立体声帧附近。
    let rx = crate::media::test_pcm(&src.path, 0.25, 48000, 2).unwrap();
    let bytes = rx.into_iter().flatten().collect::<Vec<_>>();
    let frames = bytes.len() / 8;
    assert!(frames.abs_diff(36000) <= 12, "frames={frames}");
    let peak = bytes
        .chunks_exact(8)
        .position(|p| f32::from_le_bytes(p[..4].try_into().unwrap()) > 0.5)
        .unwrap();
    assert!(peak.abs_diff(12000) <= 12, "peak={peak}");
    assert_eq!(
        bytes[peak * 8..peak * 8 + 4],
        bytes[peak * 8 + 4..peak * 8 + 8]
    );
}

const CALIBRATE: &str = include_str!("../scripts/compat/adapters.json");
const PROMPT_LIST: &str = include_str!("../examples/prompts.json");

#[test]
fn compat_canvas_lora_and_fifth_prompt() {
    let ctx = Context::default();
    let mut app = App::new(parse(CALIBRATE).unwrap(), None, String::new());
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    // 使用第一行左边的开关，命中区域旁边就是 loras 插槽，不能触发改线。
    let at = point(&app, 352., 256.5);
    gesture(&ctx, &mut app, at, at);
    assert_eq!(app.doc["nodes"][1]["widgets_values"][2][0]["active"], false);
    assert_eq!(app.doc["links"], app.saved["links"]);
    app.history(false);
    assert_eq!(app.doc, app.saved);
    let at = point(&app, 430., 256.5);
    gesture(&ctx, &mut app, at, at);
    assert!(matches!(app.widget, Some((1, 2, _))));
    let mut app = App::new(parse(PROMPT_LIST).unwrap(), None, String::new());
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    let at = point(&app, 625., 470.);
    gesture(&ctx, &mut app, at, at);
    assert!(matches!(app.widget, Some((1, 4, _))));
}

#[test]
#[ignore = "仅限 scripts/compat/stage.py 构建的隔离服务"]
fn compat_upstream_fixture() {
    // 常规测试不访问用户服务。专用副本必须显式开启并提供两个测试节点。
    let base = std::env::var("BETTER_CUI_COMPAT_SERVER").unwrap();
    assert!(base.starts_with("http://127.0.0.1:"));
    // 绘制首帧之前仅排空后端事件，不能让无渲染的 tick 消耗字体图集更新。
    let mut cpu = crate::native::Cpu::new();
    let ctx = cpu.ctx.clone();
    let catalog = backend::catalog(&base).unwrap();
    assert!(catalog["BCUI_UnitModel"].is_object());
    let mut app = App::new(parse(PROMPT_LIST).unwrap(), None, base.clone());
    app.start(true);
    drain_requests(&ctx, &mut app);
    assert!(app.status.starts_with("完成"), "{}", app.status);
    let expected = list(&app.doc["nodes"])[..2]
        .iter()
        .flat_map(|n| list(&n["widgets_values"]).iter().map(text))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(app.gallery.text["3"], expected);
    println!("ordered_prompts={}", expected.lines().count());
    let capture = std::path::Path::new("target/compat-prompts.png");
    cpu.snapshot(&mut app, Some(capture)).unwrap();
    check_capture(capture);
    // 按键与粘贴同帧到达时，提交的必须是最新值。合成文档回读后另交给独立的
    // 原版前端测试脚本，确认保存语义、空格和 Unicode 没有丢失。
    inline_click(&ctx, &mut app, 1, 4);
    find_shortcut(&ctx, &mut app, Key::A, Modifiers::COMMAND);
    tick(
        &ctx,
        &mut app,
        vec![
            Input::Paste("青山与海 (雾:1.15)".into()),
            Input::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            },
        ],
    );
    assert_eq!(app.serial, 2);
    drain_requests(&ctx, &mut app);
    assert!(app.status.starts_with("完成"), "{}", app.status);
    assert_eq!(
        app.doc["nodes"][1]["widgets_values"][4],
        "青山与海 (雾:1.15)"
    );
    assert_eq!(app.gallery.text["3"].lines().count(), 10);
    assert!(app.gallery.text["3"].ends_with("青山与海 (雾:1.15)"));
    let path = std::path::Path::new("target/compat-inline.json");
    save(&app.doc, path).unwrap();
    assert_eq!(load(path).unwrap(), app.doc);
    println!("inline_submit latest_match=true lines=10 saved=match");

    // 同时验证实例提升的宽度覆盖内部默认值和图内旁路。
    let mut graph = App::new(
        parse(include_str!("../examples/subgraph.json")).unwrap(),
        None,
        base.clone(),
    );
    graph.start(true);
    drain_requests(&ctx, &mut graph);
    assert!(graph.status.starts_with("完成"), "{}", graph.status);
    assert_eq!(graph.gallery.nodes["3"][0].thumb.resolution(), [384, 256]);
    assert_eq!(graph.doc["nodes"][3]["widgets_values"][0], 314160);
    println!("subgraph_image=384x256 seed=314160");
    // 只使用合成文字，串联真实插件的列表输出及可选输入，验证批量传播。
    let mut split = json!({"version":0.4,"nodes":[],"links":[]});
    for class in ["TextToList", "CR Text Input Switch", extensions::SHOW] {
        insert(&mut split, prompt::create(class, &catalog[class], [0., 0.])).unwrap();
    }
    split["nodes"][0]["widgets_values"] = json!(["海面 | |山林| 星光", "|"]);
    split["nodes"][1]["widgets_values"] = json!([2]);
    connect(&mut split, (0, 0), (1, 2)).unwrap();
    connect(&mut split, (1, 0), (2, 0)).unwrap();
    let mut example = App::new(split, None, base.clone());
    example.start(true);
    drain_requests(&ctx, &mut example);
    assert!(example.status.starts_with("完成"), "{}", example.status);
    assert_eq!(example.gallery.text["3"], "海面\n山林\n星光");
    println!("text_to_list=3 switch_input=2");
    let mut app = App::new(parse(CALIBRATE).unwrap(), None, base);
    for (active, strength, output) in [
        (true, 0.75, "1.7500"),
        (false, 0.75, "1.0000"),
        (true, -0.5, "0.5000"),
    ] {
        let n = &mut app.doc["nodes"][1];
        let v = &mut n["widgets_values"];
        v[2][0]["active"] = json!(active);
        v[2][0]["strength"] = json!(strength);
        v[1] = json!(format!("<lora:unit:{strength}:0.50> <lora:muted:0.25>"));
        let api = prompt::compile(&app.doc, &catalog).unwrap();
        assert!(api["2"]["inputs"]["loras"]["__value__"].is_array());
        app.start(true);
        drain_requests(&ctx, &mut app);
        assert!(app.status.starts_with("完成"), "{}", app.status);
        if active && strength > 0. {
            cpu.snapshot(
                &mut app,
                Some(std::path::Path::new("target/compat-lora.png")),
            )
            .unwrap();
            check_capture(std::path::Path::new("target/compat-lora.png"));
        }
        assert_eq!(app.gallery.text["4"], output);
        assert_eq!(app.gallery.text["7"], "(calibration:1.25)");
        println!(
            "active={active} strength={strength} model_output={} trigger={}",
            app.gallery.text["4"], app.gallery.text["7"]
        );
    }
}

#[test]
fn appended_defaults_are_visible_without_editing() {
    let mut doc = parse(crate::SAMPLE).unwrap();
    let ctx = Context::default();
    doc["nodes"][0]["type"] = json!("ModelSamplingAuraFlow");
    doc["nodes"][0]["widgets_values"] = json!([1.4]);
    let mut app = App::new(doc, None, String::new());
    app.catalog = json!({"ModelSamplingAuraFlow":{"input":{"required":{"shift":["FLOAT",{"default":1.73}]},"optional":{"sampling":[["flow","img_to_img_velocity"],{"default":"flow"}]}}}});
    app.canvas.selected = vec![0];
    app.inspector = true;
    let n = &app.doc["nodes"][0];
    let meta = &app.catalog["ModelSamplingAuraFlow"];
    let values = prompt::effective_values(n, meta, &prompt::names(n, meta));
    assert_eq!(*values, json!([1.4, "flow"]));
    app.widget = Some((0, 1, pos2(128., 276.)));
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    assert!(app.widget.is_some() && app.undo.is_empty());
    assert_eq!(app.doc, app.saved);
}

/// 校验保存结果的尺寸和分布，防止只保存了背景或丢失纹理增量的空白帧。
fn check_capture(path: &std::path::Path) {
    let pixels = image::open(path).unwrap().into_rgb8();
    assert_eq!(pixels.dimensions(), (1440, 900));
    assert!(
        pixels
            .pixels()
            .filter(|p| p[0] > 180 && p[1] > 180 && p[2] > 180)
            .count()
            > 750
    );
}

/// 不只比较端口个数，实际走过鼠标拖动、反向接线、取消和跨图撤销。
#[test]
fn subgraph_pointer_and_navigation() {
    let (ctx, mut app) = setup();
    let original = app.doc.clone();
    app.canvas.selected = vec![3, 4];
    app.action(Action::Pack).unwrap();
    let packed = app.doc.clone();
    let before = app.canvas.offset;
    app.action(Action::Open(4)).unwrap();
    tick(&ctx, &mut app, vec![]);
    assert_eq!(app.canvas.prefix.as_deref(), Some("7:"));
    let [x, y] = pair(&app.g()["inputNode"]["bounding"]);
    let source = point(&app, x + 160., y + 36. + 22.);
    let dst = point(&app, 628., 177.);
    gesture(&ctx, &mut app, source, dst);
    assert_eq!(list(&app.g()["inputs"][1]["linkIds"]).len(), 2);
    assert!(list(&app.g()["inputs"][2]["linkIds"]).is_empty());
    app.history(false);
    assert_eq!(app.doc, packed);
    let [ox, oy] = pair(&app.g()["outputNode"]["bounding"]);
    let out = point(&app, ox, oy + 36.);
    gesture(&ctx, &mut app, out, out);
    assert!(list(&app.g()["outputs"][0]["linkIds"]).is_empty());
    let src = point(&app, 858., 155.);
    gesture(&ctx, &mut app, out, src);
    assert_eq!(list(&app.g()["outputs"][0]["linkIds"]).len(), 1);
    let pos = point(&app, x + 25., y + 12.);
    gesture(&ctx, &mut app, pos, pos + vec2(23., 12.));
    assert_ne!(pair(&app.g()["inputNode"]["bounding"]), [x, y]);
    for _ in 0..3 {
        app.history(false);
    }
    assert_eq!(app.doc, packed);
    app.canvas.selected = vec![0];
    app.action(Action::Pack).unwrap();
    app.action(Action::Open(1)).unwrap();
    assert!(app.canvas.prefix.as_ref().unwrap().starts_with("7:"));
    app.back();
    assert_eq!(app.sub, Some(0));
    app.history(false);
    app.history(false);
    assert_eq!(app.sub, None);
    assert_eq!(app.doc, original);
    assert_eq!(app.canvas.offset, before);
    tick(&ctx, &mut app, vec![]);
    app.history(true);
    assert_eq!(app.doc, packed);
}

#[test]
fn subgraph_shared_definition_and_failure_rollback() {
    let (_, mut app) = setup();
    connect(&mut app.doc, (0, 0), (4, 1)).unwrap();
    app.canvas.selected = vec![3, 4];
    app.action(Action::Pack).unwrap();
    let child = &subgraphs(&app.doc)[0];
    assert_eq!(list(&child["inputs"]).len(), 2);
    assert_eq!(list(&child["inputs"][1]["linkIds"]).len(), 2);
    let fragment = crate::clipboard::copy(&app.doc, &[4]).unwrap();
    (app.doc, app.canvas.selected) =
        crate::clipboard::paste(&app.doc, None, &fragment.to_string(), None).unwrap();
    app.action(Action::Unpack).unwrap();
    assert_eq!(subgraphs(&app.doc).len(), 1);
    app.canvas.selected = vec![4];
    app.action(Action::Unpack).unwrap();
    assert!(subgraphs(&app.doc).is_empty());
    parse(&app.doc.to_string()).unwrap();
    let doc = app.doc.clone();
    let count = app.undo.len();
    assert!(app.action(Action::Unpack).is_err());
    assert_eq!(doc, app.doc);
    assert_eq!(count, app.undo.len());
}

/// 只对内置合成图排队。比对完整 RGB 像素，避免尺寸相同但接反前景背景也能通过。
#[test]
#[ignore = "需要本机隔离后端"]
fn subgraph_edit_pixels() {
    let (ctx, mut app) = setup();
    app.base = std::env::var("BETTER_CUI_TEST_SERVER").unwrap();
    assert!(app.base.starts_with("http://127.0.0.1:"));
    let execute = |a: &mut App| {
        a.start(true);
        wait_for_preview(&ctx, a);
        let file = &a.gallery.nodes["6"][0].original.as_ref().unwrap().path;
        image::load_from_memory(&std::fs::read(file).unwrap())
            .unwrap()
            .to_rgb8()
    };
    let image = execute(&mut app);
    assert_eq!(image.dimensions(), (768, 512));
    // 几何和旧式分线节点均不得影响执行像素。分支用额外工作流验证，避免把
    // 用户主动改变输入产生的色差误判为几何回归。
    use crate::routes::{Piece, branch};
    let mut routed = App::new(
        parse(include_str!("../examples/reroutes.json")).unwrap(),
        None,
        app.base.clone(),
    );
    let seg = Piece {
        edge: 1,
        end: Some(2),
    };
    routed.action(Action::Bend(seg, pos2(405., 39.))).unwrap();
    let id = *routed.canvas.points.iter().next().unwrap();
    routed.action(Action::RouteType(6)).unwrap();
    save(
        &routed.doc,
        std::path::Path::new("target/compat-route-edited.json"),
    )
    .unwrap();
    assert!(execute(&mut routed) == image, "分线后像素改变");
    println!("route_edit=legacy_and_modern pixels=393216 matched");
    branch(
        &mut routed.doc,
        Piece {
            edge: 1,
            end: Some(id),
        },
        true,
        (Some(4), 1),
    )
    .unwrap();
    save(
        &routed.doc,
        std::path::Path::new("target/compat-route-branch.json"),
    )
    .unwrap();

    // 由真实 UI 操作输出到测试目录，供原版重开比对。每一阶段仍以原始
    // 渐变像素为基准，不能让打包和展开时的两个错误相互抵消。
    let mut migrated = routed_gradient();
    migrated.base = app.base.clone();
    for (stage, action) in [("packed", Action::Pack), ("unpacked", Action::Unpack)] {
        migrated.action(action).unwrap();
        let mut points = 0;
        for g in std::iter::once(&migrated.doc).chain(subgraphs(&migrated.doc)) {
            verify_links(g).unwrap();
            points += crate::routes::Routes::read(g).unwrap().points.len();
        }
        assert_eq!(points, 6);
        save(
            &migrated.doc,
            std::path::Path::new(&format!("target/compat-route-{stage}.json")),
        )
        .unwrap();
        assert!(execute(&mut migrated) == image, "分线点迁移后像素改变");
        println!("route_migration={stage} points={points} pixels=393216 matched");
    }
    let mut dual = App::new(parse(crate::SAMPLE).unwrap(), None, app.base.clone());
    dual.canvas.selected = vec![3, 4];
    dual.action(Action::Pack).unwrap();
    let first = Piece { edge: 0, end: None };
    dual.action(Action::Bend(first, pos2(260., 89.))).unwrap();
    dual.action(Action::Open(4)).unwrap();
    dual.action(Action::Bend(first, pos2(565., 366.))).unwrap();
    dual.back();
    save(
        &dual.doc,
        std::path::Path::new("target/compat-route-child.json"),
    )
    .unwrap();
    assert!(execute(&mut dual) == image, "跨子图分线后像素改变");
    println!("route_edit=parent_and_child pixels=393216 matched");
    app.canvas.selected = vec![3, 4];
    app.action(Action::Pack).unwrap();
    for (stage, act) in [
        ("packed", None),
        ("nested", Some(Action::Pack)),
        ("inner-unpacked", Some(Action::Unpack)),
        ("unpacked", Some(Action::Unpack)),
    ] {
        if let Some(act) = act {
            app.action(act).unwrap();
        }
        for g in std::iter::once(&app.doc).chain(subgraphs(&app.doc)) {
            crate::graph::verify_links(g).unwrap();
        }
        save(
            &app.doc,
            std::path::Path::new(&format!("target/compat-{stage}.json")),
        )
        .unwrap();
        assert!(execute(&mut app) == image, "{stage} 像素不符");
        println!("subgraph_edit={stage} pixels=393216 matched");
        if stage == "packed" {
            app.action(Action::Open(4)).unwrap();
            app.canvas.selected = vec![0];
        } else if stage == "inner-unpacked" {
            app.back();
        }
    }
    // 与直接改内部节点比较，验证提升后执行的是实例值。
    let mut promoted = App::new(parse(crate::SAMPLE).unwrap(), None, app.base.clone());
    promoted.canvas.selected = vec![3, 4];
    promoted.action(Action::Pack).unwrap();
    promoted.action(Action::Open(4)).unwrap();
    promoted.action(Action::Promote(0, 1, true)).unwrap();
    promoted.action(Action::Promote(0, 0, false)).unwrap();
    promoted.back();
    promoted.doc["nodes"][4]["widgets_values"][0] = json!(120);
    prompt::sync_named(&mut promoted.doc["nodes"][4], &V::Null);
    save(
        &promoted.doc,
        std::path::Path::new("target/compat-promoted.json"),
    )
    .unwrap();
    let actual = execute(&mut promoted);
    let mut baseline = App::new(parse(crate::SAMPLE).unwrap(), None, app.base.clone());
    baseline.doc["nodes"][3]["widgets_values"][0] = json!(120);
    assert!(actual != image && actual == execute(&mut baseline));
    println!("subgraph_promoted=120 pixels=393216 matched");
    // 执行侧验证先把有外部连线的端口和提升参数交错排列，再移除端口。
    // 每步都保留工作流供原版前端重开，防止仅 Rust 可读的自洽错位。
    use crate::subgraph::ports::Change;
    promoted.action(Action::Open(4)).unwrap();
    let stage = |a: &App, name: &str| {
        for g in [&a.doc, a.g()] {
            verify_links(g).unwrap();
        }
        save(
            &a.doc,
            std::path::Path::new(&format!("target/compat-port-{name}.json")),
        )
        .unwrap();
    };
    promoted
        .apply_port(true, 1, &Change::Label("主画面".into()))
        .unwrap();
    promoted
        .apply_port(false, 1, &Change::Label("蒙版".into()))
        .unwrap();
    stage(&promoted, "label");
    promoted.apply_port(true, 2, &Change::Move(0)).unwrap();
    promoted.apply_port(true, 3, &Change::Move(0)).unwrap();
    promoted.apply_port(false, 1, &Change::Move(0)).unwrap();
    stage(&promoted, "move");
    assert!(execute(&mut promoted) == actual);
    promoted.apply_port(true, 0, &Change::Remove).unwrap();
    promoted.apply_port(false, 0, &Change::Remove).unwrap();
    stage(&promoted, "remove");
    assert!(execute(&mut promoted) == image);
    promoted.apply_port(true, 0, &Change::Disconnect).unwrap();
    stage(&promoted, "disconnect");
    println!("port_edits moved=393216 restored=393216 pixels matched");
    let doc = parse(include_str!("../examples/subgraph.json")).unwrap();
    let (flat, _) = crate::subgraph::unpack(&doc, None, &[1], &app.catalog).unwrap();
    let mut restored = App::new(flat, None, app.base);
    restored.start(true);
    wait_for_preview(&ctx, &mut restored);
    assert_eq!(
        restored.gallery.nodes["3"][0].thumb.resolution(),
        [384, 256]
    );
}

/// 提升数值控件并把内部已有分支的输出也开放给父图。复制后两个实例必须
/// 获得相同端口，但后续调整参数只修改其中一个实例。
#[test]
fn subgraph_promote_with_mouse() {
    let (ctx, mut a) = setup();
    a.canvas.selected = vec![3, 4];
    a.action(Action::Pack).unwrap();
    let data = crate::clipboard::copy(&a.doc, &[4]).unwrap().to_string();
    (a.doc, _) = crate::clipboard::paste(&a.doc, None, &data, None).unwrap();
    a.action(Action::Open(4)).unwrap();
    tick(&ctx, &mut a, vec![]);
    let [x, y] = pair(&a.g()["inputNode"]["bounding"]);
    let add = point(&a, x + 160., y + 102.);
    let left = point(&a, 320., 442.);
    gesture(&ctx, &mut a, left, add);
    assert_eq!(a.g()["inputs"][3]["name"], "left", "{}", a.status);
    let row = point(&a, 390., 442.);
    gesture(&ctx, &mut a, row, row);
    assert!(a.widget.is_none(), "接线后的模板值不应被当作实时参数");
    let [x, y] = pair(&a.g()["outputNode"]["bounding"]);
    let add = point(&a, x, y + 58.);
    let mask = point(&a, 539., 420.);
    gesture(&ctx, &mut a, add, mask);
    assert_eq!(a.g()["outputs"][1]["name"], "MASK");
    let sub_id = a.current_id();
    a.back();
    for idx in [4, 5] {
        assert_eq!(a.doc["nodes"][idx]["widgets_values"], json!([768]));
        assert_eq!(a.doc["nodes"][idx]["inputs"][3]["widget"]["name"], "left");
        assert_eq!(a.doc["nodes"][idx]["outputs"][1]["type"], "MASK");
    }
    a.doc["nodes"][4]["widgets_values"][0] = json!(120);
    a.action(Action::Unpack).unwrap();
    assert_eq!(a.g()["nodes"][5]["widgets_values"][0], 120);
    assert_eq!(a.g()["nodes"][4]["widgets_values"][0], 768);
    a.canvas.selected = vec![4];
    a.action(Action::Unpack).unwrap();
    // 回包时间晚于实例删除时，不能按旧的下标写入父图中相同的节点。
    let before = a.doc.clone();
    a.event(
        &ctx,
        Event::Uploaded(
            sub_id,
            before["nodes"][0].clone(),
            "uploaded.png".into(),
            egui::ColorImage::filled([1, 1], C::WHITE),
            None,
        ),
    );
    assert_eq!(a.doc, before);
}

#[test]
fn repair_requires_consistent_targets_and_undo_restores_input() {
    let (_, mut a) = setup();
    let original = a.doc.clone();
    a.doc["nodes"][0]["outputs"][0]["links"] = json!([12345]);
    let broken = a.doc.clone();
    assert!(verify_links(&broken).is_err());
    a.repair().unwrap();
    assert_eq!(a.doc, original);
    a.history(false);
    assert_eq!(a.doc, broken);
    a.doc["nodes"][4]["inputs"][0]["link"] = json!(999);
    let invalid = a.doc.clone();
    assert!(a.repair().is_err());
    assert_eq!(a.doc, invalid);
}

/// 一次拖放、普通加载器替换、Manager 追加和同步触发词都走正式事件路径。
/// 验证真实后端按所选模型合并秩一补丁，非 ASCII 路径必须拿到正确的权重。
#[test]
#[ignore = "需要带有合成模型库和触发词测试路由的隔离服务"]
fn compat_upstream_fixture_model_library() {
    let base = std::env::var("BETTER_CUI_COMPAT_SERVER").unwrap();
    assert!(base.starts_with("http://127.0.0.1:"));
    let ctx = Context::default();
    let mut a = App::new(parse(CALIBRATE).unwrap(), None, base.clone());
    a.open_models(&ctx, true, false).unwrap();
    assert!(a.catalog["BCUI_UnitModel"].is_object());
    assert_eq!(a.models.entries.len(), 8);
    assert_eq!(a.models.preview_count(), 7);
    let index = a
        .models
        .entries
        .iter()
        .position(|m| m.name.contains("蓝色 #2"))
        .unwrap();
    let file = a.models.entries[index].name.clone();
    a.models.loader = 1;
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let from = a
        .models
        .cards
        .iter()
        .find(|(i, _)| *i == index)
        .unwrap()
        .1
        .center();
    let dest = pos2(760., 355.);
    let world = a.canvas.world(dest);
    gesture(&ctx, &mut a, from, dest);
    assert_eq!(a.canvas.selected, [7], "{}", a.status);
    let n = &a.doc["nodes"][7];
    assert_eq!(n["type"], "LoraLoaderModelOnly");
    assert_eq!(n["widgets_values"][0], file);
    assert!(world.distance(Pos2::from(pair(&n["pos"]))) < 0.1);
    // 将同一拖放节点连到测试模型，不依赖 Manager，独立检查原生节点解析的目录和斜杠。
    let mut native_doc = a.doc.clone();
    delete(&mut native_doc, &[1, 4, 5, 6]);
    connect(&mut native_doc, (0, 0), (3, 0)).unwrap();
    connect(&mut native_doc, (3, 0), (1, 0)).unwrap();
    verify_links(&native_doc).unwrap();
    save(
        &native_doc,
        std::path::Path::new("target/compat-native-model.json"),
    )
    .unwrap();
    let mut native = App::new(native_doc, None, base.clone());
    native.start(true);
    drain_requests(&ctx, &mut native);
    assert!(native.status.starts_with("完成"), "{}", native.status);
    assert_eq!(native.gallery.text["4"], "3.0000");
    println!("native_model_output={}", native.gallery.text["4"]);
    let unit = a
        .models
        .entries
        .iter()
        .position(|m| m.name == "unit.safetensors")
        .unwrap();
    // 提升原生加载器的 COMBO，更新父图实例而保留子图模板与所有边。
    native.models.entries = a.models.entries.clone();
    native.models.loader = 1;
    native.canvas.selected = vec![3];
    native.action(Action::Pack).unwrap();
    native.action(Action::Open(3)).unwrap();
    native.action(Action::Promote(0, 1, true)).unwrap();
    native.canvas.selected = vec![0];
    let before = native.doc.clone();
    native.apply_model(unit, true, Pos2::ZERO).unwrap();
    assert_eq!(native.doc["definitions"], before["definitions"]);
    assert_eq!(
        native.doc["nodes"][3]["widgets_values"][0],
        "unit.safetensors"
    );
    native.history(false);
    assert_eq!(native.doc, before);
    native.history(true);
    native.back();
    save(
        &native.doc,
        std::path::Path::new("target/compat-instance-model.json"),
    )
    .unwrap();
    native.start(true);
    drain_requests(&ctx, &mut native);
    assert!(native.status.starts_with("完成"), "{}", native.status);
    assert_eq!(native.gallery.text["4"], "2.0000");
    println!("instance_model_output={}", native.gallery.text["4"]);
    a.apply_model(unit, true, Pos2::ZERO).unwrap();
    assert_eq!(a.doc["nodes"][7]["widgets_values"][0], "unit.safetensors");
    a.history(false);
    assert_eq!(a.doc["nodes"][7]["widgets_values"][0], file);
    a.history(false);
    assert_eq!(a.doc, a.saved);
    // Manager 模式追加后保留旧行、独立 CLIP 权重以及禁用的条目。
    a.canvas.selected = vec![1];
    a.apply_model(index, true, Pos2::ZERO).unwrap();
    assert!(a.apply_model(index, true, Pos2::ZERO).is_err());
    let loader = &a.doc["nodes"][1]["widgets_values"];
    assert_eq!(loader[2][2]["name"], "Studio/蓝色 #2");
    assert!(text(&loader[1]).ends_with("<lora:Studio/蓝色 #2:1>"));
    assert_eq!(loader[2][0]["clipStrength"], "0.50");
    assert_eq!(loader[2][1]["active"], false);
    connect(&mut a.doc, (1, 2), (5, 3)).unwrap();
    // 回包期间的编辑不可丢失，重新同步才写入。
    a.sync_triggers(1);
    a.doc["nodes"][5]["title"] = json!("Edited during query");
    drain_requests(&ctx, &mut a);
    assert!(a.status.contains("过期"), "{}", a.status);
    a.doc["nodes"][5]["title"] = json!("触发词 · 强度筛选");
    let before = a.doc.clone();
    a.sync_triggers(5);
    drain_requests(&ctx, &mut a);
    assert_eq!(a.status, "触发词已同步");
    let toggles = &a.doc["nodes"][5]["widgets_values"];
    assert_eq!(toggles[4], "calibration,, blue, sky,, mist");
    assert_eq!(toggles[3][0]["strength"], 1.25);
    assert_eq!(toggles[3][1]["items"][1]["text"], "sky");
    a.history(false);
    assert_eq!(a.doc, before);
    a.history(true);
    a.doc["nodes"][5]["widgets_values"][3][1]["items"][1]["active"] = json!(false);
    a.start(true);
    drain_requests(&ctx, &mut a);
    assert!(a.status.starts_with("完成"), "{}", a.status);
    assert_eq!(a.gallery.text["4"], "3.7500");
    assert_eq!(a.gallery.text["7"], "(calibration:1.25), blue, mist");
    println!(
        "library_entries=8 previews=7 strength_output={} trigger={}",
        a.gallery.text["4"], a.gallery.text["7"]
    );
    let mut cpu = crate::native::Cpu::new();
    // 自动联动只在显式开启后执行，撤销应在一步内同时恢复条目和触发词。
    let previous = a.doc.clone();
    a.auto_triggers = true;
    a.action(Action::ToggleLora(1, 2)).unwrap();
    tick(&ctx, &mut a, vec![]);
    drain_requests(&ctx, &mut a);
    assert_eq!(a.doc["nodes"][5]["widgets_values"][4], "calibration");
    a.history(false);
    assert_eq!(a.doc, previous);
    let mut capture = App::new(a.doc, None, base);
    capture.open_models(&cpu.ctx, true, false).unwrap();
    capture.gallery.text = a.gallery.text;
    capture.models.loader = 2;
    capture.canvas.selected = vec![1];
    let file = std::path::Path::new("target/model-library.png");
    cpu.snapshot(&mut capture, Some(file)).unwrap();
    check_capture(file);
}

#[test]
fn model_library_trigger_chip_pointer() {
    let ctx = Context::default();
    let mut a = App::new(parse(CALIBRATE).unwrap(), None, String::new());
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let chip = point(&a, 365., 656.);
    gesture(&ctx, &mut a, chip, chip);
    assert_eq!(a.doc["nodes"][5]["widgets_values"][3][0]["active"], false);
    assert!(a.widget.is_none());
    a.history(false);
    assert_eq!(a.doc, a.saved);
}

/// winit 独立发送修饰键变化，单独构造 Key 事件无法覆盖 Ctrl+F 与 F 的冲突。
fn find_shortcut(ctx: &Context, app: &mut App, key: Key, mods: Modifiers) {
    let raw = RawInput {
        events: vec![
            Input::ModifiersChanged(mods),
            Input::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: mods,
            },
        ],
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
        ..Default::default()
    };
    ctx.run_ui(raw, |ui| app.ui(ui)).textures_delta.clear();
    // 一次调用代表一次完整击键。仅松开修饰键会让 egui 把下一次
    // 同键按下识别为长按重复，无法测试连续两次切换状态。
    tick(
        ctx,
        app,
        vec![
            Input::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: mods,
            },
            Input::ModifiersChanged(Modifiers::NONE),
        ],
    );
}

#[test]
fn finder_keyboard_navigation_keeps_document_and_selection() {
    let (ctx, mut a) = setup();
    a.canvas.offset += vec2(65., 85.);
    let before = a.canvas.offset;
    a.canvas.selected = vec![2];
    find_shortcut(&ctx, &mut a, Key::F, Modifiers::COMMAND);
    tick(&ctx, &mut a, vec![]);
    assert!(a.finder.is_some());
    assert_eq!(a.canvas.offset, before);
    find_shortcut(&ctx, &mut a, Key::Escape, Modifiers::NONE);
    tick(&ctx, &mut a, vec![]);
    assert!(a.finder.is_none());
    assert_eq!(a.canvas.selected, [2]);
    find_shortcut(&ctx, &mut a, Key::F, Modifiers::COMMAND);
    tick(&ctx, &mut a, vec![]);
    tick(&ctx, &mut a, vec![Input::Text("空图像".into())]);
    find_shortcut(&ctx, &mut a, Key::ArrowDown, Modifiers::NONE);
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    tick(&ctx, &mut a, vec![]);
    assert!(a.finder.is_none());
    assert_eq!(a.canvas.selected, [1]);
    let expected = crate::canvas::bounds(&a.doc["nodes"][1]).center();
    assert!(a.canvas.world(a.canvas.center).distance(expected) < 0.001);
    assert_eq!(a.doc, a.saved);
    assert!(a.undo.is_empty());
}

#[test]
fn finder_jumps_to_definition_and_preserves_undo() {
    let (ctx, mut a) = setup();
    a.canvas.selected = vec![3, 4];
    a.action(Action::Pack).unwrap();
    tick(&ctx, &mut a, vec![]);
    let packed = a.doc.clone();
    find_shortcut(&ctx, &mut a, Key::F, Modifiers::COMMAND);
    tick(&ctx, &mut a, vec![]);
    tick(&ctx, &mut a, vec![Input::Text("子图 #4".into())]);
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    tick(&ctx, &mut a, vec![]);
    assert_eq!(a.sub, Some(0));
    assert_eq!(a.canvas.prefix, None);
    assert_eq!(a.g()["nodes"][a.canvas.selected[0]]["id"], 4);
    assert_eq!(a.doc, packed);
    a.history(false);
    tick(&ctx, &mut a, vec![]);
    assert!(a.sub.is_none());
    assert_eq!(a.dirty, Some(false));
    assert_eq!(a.doc, a.saved);
}

#[test]
fn cached_geometry_tracks_each_drag_step_then_undo() {
    let (ctx, mut a) = setup();
    a.canvas.selected = vec![0];
    a.action(Action::Checkpoint).unwrap();
    for _ in 0..2 {
        a.action(Action::Move(vec2(260., 0.))).unwrap();
        assert!(a.geometry.is_none());
        tick(&ctx, &mut a, vec![]);
        assert!(a.geometry.is_some());
        assert_eq!(a.dirty, Some(true));
    }
    a.history(false);
    assert!(a.geometry.is_none());
    tick(&ctx, &mut a, vec![]);
    let pos = point(&a, 75., -15.);
    gesture(&ctx, &mut a, pos, pos);
    assert_eq!(a.canvas.selected, [0]);
    assert_eq!(a.dirty, Some(false));
}

/// 用真实输入路径移动可见的起点，远端始终在屏幕外。只比较画布中间的线，
/// 排除节点选框、鼠标和历史按钮状态变化；每个截面应有线，撤销后恢复原像素。
#[test]
fn long_crossings_pointer_drag_and_undo() {
    let tmp = tempfile::tempdir().unwrap();
    for mode in ["spline", "linear", "straight"] {
        let mut doc = crate::probe::stress(2, false).unwrap();
        doc["nodes"][1]["pos"] = json!([18000, 4000]);
        let mut a = App::new(doc, None, String::new());
        a.canvas.fit = false;
        a.canvas.zoom = 1.;
        a.canvas.offset = vec2(100., 180.);
        let ctx = Context::default();
        let mut cpu = crate::native::Cpu::new();
        let style = crate::canvas::links::Style::parse(mode).unwrap();
        style.set(&ctx);
        style.set(&cpu.ctx);
        for _ in 0..3 {
            tick(&ctx, &mut a, vec![]);
        }
        let path = tmp.path().join("line.png");
        let mut capture = |a: &mut App| {
            cpu.snapshot(a, Some(&path)).unwrap();
            let pixels = image::open(&path).unwrap().into_rgb8();
            (700..1100)
                .map(|x| {
                    let ys = (100..780)
                        .filter(|&y| {
                            let [r, _, b] = pixels.get_pixel(x, y).0;
                            b > 150 && b.saturating_sub(r) > 35
                        })
                        .collect::<Vec<_>>();
                    assert!(!ys.is_empty(), "{mode} x={x}");
                    ys
                })
                .collect::<Vec<_>>()
        };
        let original = capture(&mut a);
        let start = point(&a, 65., -15.);
        gesture(&ctx, &mut a, start, start + vec2(0., 115.));
        assert_eq!(a.undo.len(), 1);
        let moved = capture(&mut a);
        assert!(
            moved
                .iter()
                .zip(&original)
                .all(|(new, old)| new[0] > old[0] + 95),
            "{mode}"
        );
        find_shortcut(&ctx, &mut a, Key::Z, Modifiers::COMMAND);
        assert_eq!(a.doc, a.saved);
        assert!(original == capture(&mut a), "{mode}");
    }
}

/// 端点距离超过直绘尺寸限制时，视口内仍应有连续蓝色 IMAGE 连线。
/// 复用同一套字体和缓冲，长短路径交替绘制不应残留旧像素。
#[test]
fn offscreen_endpoints_do_not_erase_the_canvas() {
    let mut doc = crate::probe::stress(2, false).unwrap();
    doc["nodes"][1]["pos"] = json!([18000, 0]);
    let mut a = App::new(doc, None, String::new());
    a.canvas.fit = false;
    a.canvas.offset = vec2(40., 350.);
    let mut cpu = crate::native::Cpu::new();
    let tmp = tempfile::tempdir().unwrap();
    for (i, long) in [true, false, true].into_iter().enumerate() {
        a.edit()["nodes"][1]["pos"][0] = json!(if long { 18000 } else { 400 });
        let path = tmp.path().join(format!("{i}.png"));
        cpu.snapshot(&mut a, Some(&path)).unwrap();
        let img = image::open(path).unwrap().into_rgb8();
        let visible = (800..1200)
            .filter(|&x| (361..369).any(|y| img.get_pixel(x, y)[2] > 150))
            .count();
        assert_eq!(visible, if long { 400 } else { 0 });
    }
}

/// 与 scripts/compat/gestures.py 使用同一初始视口与指针路径。除最终位置，
/// 还检查分帧移动只写一个撤销点，撤销/重做的组合键和滚轮锚点一致。
#[test]
fn viewport_drag_keyboard_and_zoom() {
    let (ctx, mut a) = setup();
    a.canvas.offset = vec2(200., 240.);
    a.canvas.zoom = 1.;
    a.canvas.fit = false;
    tick(&ctx, &mut a, vec![]);
    let start = pos2(275., 225.);
    let button = |pos, pressed| Input::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    tick(
        &ctx,
        &mut a,
        vec![Input::PointerMoved(start), button(start, true)],
    );
    for step in 1..=5 {
        tick(
            &ctx,
            &mut a,
            vec![Input::PointerMoved(start + vec2(9., 6.) * step as f32)],
        );
    }
    tick(&ctx, &mut a, vec![button(pos2(320., 255.), false)]);
    let position = |a: &App| pair(&a.doc["nodes"][0]["pos"]);
    assert_eq!(position(&a), [45., 30.]);
    assert_eq!(a.undo.len(), 1);
    find_shortcut(&ctx, &mut a, Key::Z, Modifiers::COMMAND);
    assert_eq!(position(&a), [0., 0.]);
    find_shortcut(&ctx, &mut a, Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(position(&a), [45., 30.]);
    let cursor = pos2(750., 450.);
    let anchor = a.canvas.world(cursor);
    tick(&ctx, &mut a, vec![Input::PointerMoved(cursor)]);
    tick(
        &ctx,
        &mut a,
        vec![Input::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0., 1.),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        }],
    );
    for _ in 0..45 {
        tick(&ctx, &mut a, vec![]);
    }
    let err = a.canvas.world(cursor).distance(anchor);
    println!(
        "drag=45/30 undo=0/0 redo=45/30 wheel_zoom={:.5} anchor_error={:.6}",
        a.canvas.zoom, err
    );
    assert!((a.canvas.zoom - 1.1).abs() < 0.0001 && err < 0.01);
}

/// 经过浏览器重存的实例可以不再包含未连线的 widget。两份实例各自持有不同的
/// 数值，编辑定义时两边的参数必须保持绑定，外部连线仍指向原端口。
#[test]
fn shared_ports_move_and_remove_with_compressed_instance() {
    use crate::subgraph::ports::Change;
    let (_, mut a) = setup();
    a.canvas.selected = vec![3, 4];
    a.action(Action::Pack).unwrap();
    let data = crate::clipboard::copy(&a.doc, &[4]).unwrap().to_string();
    (a.doc, _) = crate::clipboard::paste(&a.doc, None, &data, None).unwrap();
    a.action(Action::Open(4)).unwrap();
    for slot in [1, 2] {
        a.action(Action::Promote(0, slot, true)).unwrap();
    }
    a.action(Action::Promote(0, 0, false)).unwrap();
    let compressed = &mut a.doc["nodes"][5];
    compressed["widgets_values"] = json!([30, 50]);
    prompt::sync_named(compressed, &V::Null);
    compressed["inputs"].as_array_mut().unwrap().truncate(3);
    let original = a.doc.clone();
    let depth = a.undo.len();
    a.apply_port(true, 4, &Change::Move(0)).unwrap();
    for (idx, expected) in [(4, json!([512, 768])), (5, json!([50, 30]))] {
        let n = &a.doc["nodes"][idx];
        assert_eq!(n["widgets_values"], expected);
        assert_eq!(prompt::names(n, &V::Null), ["top", "left"]);
        assert_eq!(n["widgets_values_named"]["top"], expected[0]);
        assert_eq!(n["widgets_values_named"]["left"], expected[1]);
    }
    assert_eq!(list(&a.doc["nodes"][5]["inputs"]).len(), 3);
    a.apply_port(true, 0, &Change::Remove).unwrap();
    assert_eq!(a.doc["nodes"][4]["widgets_values"], json!([768]));
    assert_eq!(a.doc["nodes"][5]["widgets_values"], json!([30]));
    assert!(
        a.doc["nodes"][5]["widgets_values_named"]
            .get("top")
            .is_none()
    );
    assert!(a.g()["nodes"][0]["inputs"][2]["link"].is_null());
    a.apply_port(false, 0, &Change::Move(1)).unwrap();
    assert_eq!(a.doc["nodes"][4]["outputs"][1]["name"], "IMAGE");
    a.apply_port(false, 1, &Change::Remove).unwrap();
    assert!(a.doc["nodes"][3]["inputs"][0]["link"].is_null());
    assert_eq!(a.doc["nodes"][5]["outputs"][0]["name"], "MASK");
    for g in [&a.doc, a.g()] {
        verify_links(g).unwrap();
    }
    assert_eq!(a.undo.len(), depth + 4);
    for _ in 0..4 {
        a.history(false);
    }
    assert_eq!(a.doc, original);
    // 第二个实例有陈旧端口时，要回滚前面已完成的修改，不能占用撤销或重做位置。
    a.doc["nodes"][5]["inputs"][0]["name"] = json!("stale");
    let broken = a.doc.clone();
    assert!(a.apply_port(true, 0, &Change::Remove).is_err());
    assert_eq!(a.doc, broken);
    assert_eq!((a.undo.len(), a.redo.len()), (depth, 4));
}

#[test]
fn port_disconnect_leaves_parent_and_removal_detaches_every_branch() {
    use crate::subgraph::ports::Change;
    let (_, mut a) = setup();
    connect(&mut a.doc, (0, 0), (4, 1)).unwrap();
    a.canvas.selected = vec![3, 4];
    a.action(Action::Pack).unwrap();
    a.action(Action::Open(4)).unwrap();
    let before = a.doc.clone();
    let [l1, l2] = list(&a.g()["inputs"][1]["linkIds"]) else {
        panic!("应有两个分支")
    };
    let ids = [l1.clone(), l2.clone()];
    a.apply_port(true, 1, &Change::Disconnect).unwrap();
    assert_eq!(a.doc["nodes"], before["nodes"]);
    assert_eq!(a.doc["links"], before["links"]);
    assert!(
        list(&a.g()["links"])
            .iter()
            .all(|l| !ids.contains(slot(l, 0)))
    );
    assert!(list(&a.g()["inputs"][1]["linkIds"]).is_empty());
    a.history(false);
    let source = a.doc["nodes"][4]["inputs"][1]["link"].clone();
    a.apply_port(true, 1, &Change::Remove).unwrap();
    assert!(!list(&a.doc["nodes"][0]["outputs"][0]["links"]).contains(&source));
    assert_eq!(list(&a.doc["nodes"][4]["inputs"]).len(), 1);
    for g in [&a.doc, a.g()] {
        verify_links(g).unwrap();
    }
    a.history(false);
    assert_eq!(a.doc, before);
}

#[test]
fn port_editor_right_click_name_and_escape() {
    let (ctx, mut a) = setup();
    a.canvas.selected = vec![3, 4];
    a.action(Action::Pack).unwrap();
    a.action(Action::Open(4)).unwrap();
    tick(&ctx, &mut a, vec![]);
    let original = a.doc.clone();
    let [x, y] = pair(&a.g()["inputNode"]["bounding"]);
    let pos = point(&a, x + 96., y + 58.);
    for pressed in [true, false] {
        tick(
            &ctx,
            &mut a,
            vec![
                Input::PointerMoved(pos),
                Input::PointerButton {
                    pos,
                    button: PointerButton::Secondary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
    tick(&ctx, &mut a, vec![]);
    assert_eq!(
        a.ports.as_ref().map(|p| (p.input, p.index)),
        Some((true, 1))
    );
    tick(&ctx, &mut a, vec![Input::Text("主画面".into())]);
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    assert_eq!(a.g()["inputs"][1]["label"], "主画面");
    assert_eq!(a.doc["nodes"][4]["inputs"][1]["label"], "主画面");
    assert_eq!(a.doc["nodes"][4]["inputs"][1]["name"], "destination");
    find_shortcut(&ctx, &mut a, Key::Escape, Modifiers::NONE);
    assert!(a.ports.is_none());
    assert_eq!(a.sub, Some(0));
    a.history(false);
    assert_eq!(a.doc, original);
}

/// 父实例也可以位于另一个定义内。此时外层是对象格式连线，内部与外层可有
/// 相同数字编号，应仅改当前图上的端点。移动再移回需保留未知连线字段。
#[test]
fn nested_port_edits_keep_object_links_and_refuse_lossy_removal() {
    use crate::subgraph::ports::Change;
    let (_, mut a) = setup();
    a.canvas.selected = vec![3, 4];
    a.action(Action::Pack).unwrap();
    a.action(Action::Open(4)).unwrap();
    a.canvas.selected = vec![0, 1];
    a.action(Action::Pack).unwrap();
    let outer = a.sub.unwrap();
    let inst = a.canvas.selected[0];
    a.action(Action::Open(inst)).unwrap();
    assert_ne!(a.sub, Some(outer));
    let id = a.g()["inputs"][0]["name"].clone();
    let outer_node = &subgraphs(&a.doc)[outer]["nodes"][inst];
    let wire_id = outer_node["inputs"][0]["link"].clone();
    let edge = list(&subgraphs(&a.doc)[outer]["links"])
        .iter()
        .position(|l| l["id"] == wire_id)
        .unwrap();
    graph_mut(&mut a.doc, Some(outer))["links"][edge]["future"] = json!({"flag":true});
    let before = a.doc.clone();
    a.apply_port(true, 0, &Change::Move(2)).unwrap();
    assert_eq!(a.g()["inputs"][2]["name"], id);
    let changed = &subgraphs(&a.doc)[outer]["links"][edge];
    assert_eq!(changed["target_slot"], 2);
    assert_eq!(changed["future"]["flag"], true);
    assert_eq!(a.doc["links"], before["links"]);
    let snapshot = a.doc.clone();
    assert!(a.apply_port(true, 2, &Change::Remove).is_err());
    assert_eq!(a.doc, snapshot);
    a.apply_port(true, 2, &Change::Move(0)).unwrap();
    assert_eq!(a.doc, before);
}

/// 用真实绘制的按钮中心点击，避免字体差异导致固定像素坐标点击到相邻操作。
#[test]
fn port_panel_reorder_and_confirm_removal() {
    let (ctx, mut a) = setup();
    a.canvas.selected = vec![3, 4];
    a.action(Action::Pack).unwrap();
    a.action(Action::Open(4)).unwrap();
    a.open_ports(false).unwrap();
    let before = a.doc.clone();
    let click = |a: &mut App, label: &str| {
        for _ in 0..12 {
            tick(&ctx, a, vec![]);
        }
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| a.ui(ui));
        out.textures_delta.clear();
        let pos = out
            .shapes
            .iter()
            .rev()
            .find_map(|s| {
                if let egui::Shape::Text(t) = &s.shape
                    && t.galley.text() == label
                {
                    Some(t.pos + t.galley.size() * 0.5)
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("找不到按钮 {label}"));
        gesture(&ctx, a, pos, pos);
    };
    click(&mut a, "↓ 下移");
    assert_eq!(a.g()["inputs"][1]["name"], "mask");
    let moved = a.doc.clone();
    click(&mut a, "删除端口…");
    assert_eq!(a.doc, moved);
    click(&mut a, "取消");
    assert_eq!(a.doc, moved);
    click(&mut a, "删除端口…");
    click(&mut a, "确认删除");
    assert_eq!(list(&a.g()["inputs"]).len(), 2);
    click(&mut a, "关闭");
    assert!(a.ports.is_none());
    a.history(false);
    assert_eq!(a.doc, moved);
    a.history(false);
    assert_eq!(a.doc, before);
}

#[test]
fn route_pointer_insert_move_branch_delete_and_undo() {
    use crate::routes::Routes;
    let (ctx, mut app) = setup();
    // 两端切向量相等，未分段曲线的 t=0.5 正好是两个端点的中点。
    let mid = point(&app, 425., 85.);
    tick(
        &ctx,
        &mut app,
        vec![Input::ModifiersChanged(Modifiers::ALT)],
    );
    gesture(&ctx, &mut app, mid, mid);
    tick(
        &ctx,
        &mut app,
        vec![Input::ModifiersChanged(Modifiers::NONE)],
    );
    assert_eq!(app.canvas.points, std::collections::HashSet::from([1]));
    let before = app.doc.clone();
    let end = mid + vec2(18., 22.);
    gesture(&ctx, &mut app, mid, end);
    let moved = app.doc.clone();
    let route = Routes::read(&moved).unwrap();
    assert!((Pos2::from(pair(&route.points[0]["pos"])) - app.canvas.world(end)).length() < 0.1);
    app.history(false);
    assert_eq!(app.doc, before);
    app.history(true);
    assert_eq!(app.doc, moved);
    tick(
        &ctx,
        &mut app,
        vec![Input::ModifiersChanged(Modifiers::SHIFT)],
    );
    let dst = point(&app, 628., 177.);
    gesture(&ctx, &mut app, end, dst);
    tick(
        &ctx,
        &mut app,
        vec![Input::ModifiersChanged(Modifiers::NONE)],
    );
    let branched = app.doc.clone();
    let route = Routes::read(&branched).unwrap();
    assert_eq!(route.points[0]["linkIds"], json!([2, 6]));
    verify_links(&app.doc).unwrap();
    gesture(&ctx, &mut app, end, end);
    find_shortcut(&ctx, &mut app, Key::Delete, Modifiers::NONE);
    assert_eq!(app.doc["links"], branched["links"]);
    assert!(Routes::read(&app.doc).unwrap().points.is_empty());
    app.history(false);
    assert_eq!(app.doc, branched);
    app.history(false);
    assert_eq!(app.doc, moved);
}

/// 同一条逻辑路径在子图两边分别存为 v0.4 和 v1，移除接口必须清理两份索引。
#[test]
fn route_port_cleanup_across_versions() {
    use crate::routes::{Piece, Routes};
    let (_, mut app) = setup();
    app.canvas.selected = vec![3, 4];
    app.action(Action::Pack).unwrap();
    let link = app.doc["nodes"][4]["inputs"][0]["link"].clone();
    let insert = |a: &mut App, id: &V| {
        let g = a.g();
        let edge = list(&g["links"])
            .iter()
            .position(|l| slot(l, 0) == id)
            .unwrap();
        a.action(Action::Bend(Piece { edge, end: None }, pos2(260., 360.)))
            .unwrap();
    };
    insert(&mut app, &link);
    app.action(Action::Open(4)).unwrap();
    let id = app.g()["inputs"][0]["linkIds"][0].clone();
    insert(&mut app, &id);
    assert_eq!(app.g()["state"]["lastRerouteId"], 2);
    // 从旧版主图粘入对象格式子图，同一选区重复粘贴也不能覆盖其它层级的点。
    let mixed = parse(include_str!("../examples/reroutes.json")).unwrap();
    let frag = crate::clipboard::copy(&mixed, &[0, 4]).unwrap().to_string();
    let (pasted, _) = crate::clipboard::paste(&app.doc, app.sub, &frag, None).unwrap();
    verify_links(&pasted).unwrap();
    let routes = Routes::read(&pasted).unwrap();
    assert_eq!(routes.paths.last().unwrap(), &vec![3, 4]);
    assert_eq!(pasted["state"]["lastRerouteId"], 4);
    assert_eq!(app.doc["extra"]["linkExtensions"][0]["parentId"], 1);
    let before = app.doc.clone();
    app.apply_port(true, 0, &crate::subgraph::ports::Change::Remove)
        .unwrap();
    for g in [&app.doc, app.g()] {
        assert!(Routes::read(g).unwrap().points.is_empty());
        verify_links(g).unwrap();
    }
    app.history(false);
    assert_eq!(app.doc, before);
}

#[test]
fn route_legacy_node_layout_and_toggle() {
    let mut a = App::new(
        parse(include_str!("../examples/reroutes.json")).unwrap(),
        None,
        String::new(),
    );
    let n = &a.doc["nodes"][6];
    assert_eq!(
        crate::canvas::bounds(n),
        Rect::from_min_size(pos2(430., 245.), vec2(75., 26.))
    );
    a.action(Action::RouteType(6)).unwrap();
    assert_eq!(a.doc["nodes"][6]["outputs"][0]["name"], "IMAGE");
    assert_eq!(pair(&a.doc["nodes"][6]["size"]), [82., 26.]);
    a.action(Action::RouteType(6)).unwrap();
    assert_eq!(a.doc["nodes"][6]["outputs"][0]["name"], "");
}

/// 覆盖入线、内部连线、出线和跨边界两段。位置故意不与节点重叠，便于鼠标回放。
fn routed_gradient() -> App {
    let mut a = App::new(parse(crate::SAMPLE).unwrap(), None, String::new());
    for (edge, x, y) in [
        (0, 280., 370.),
        (1, 284., 110.),
        (1, 525., 100.),
        (3, 555., 307.),
        (4, 840., 80.),
        (4, 899., 200.),
    ] {
        a.action(Action::Bend(
            crate::routes::Piece { edge, end: None },
            pos2(x, y),
        ))
        .unwrap();
    }
    a.canvas.selected = vec![3, 4];
    a.canvas.points = [3, 4, 5].into();
    a
}

/// 先检查引用，再比较各条线上的有序点列。展开后节点、边与点编号均可能变化。
fn route_positions(g: &V) -> Vec<Vec<[f32; 2]>> {
    let r = crate::routes::Routes::read(g).unwrap();
    verify_links(g).unwrap();
    let mut paths: Vec<_> = r
        .paths
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| {
            p.iter()
                .map(|id| {
                    let point = r.points.iter().find(|v| v["id"] == *id).unwrap();
                    pair(&point["pos"])
                })
                .collect::<Vec<_>>()
        })
        .collect();
    paths.sort_by(|a, b| a.partial_cmp(b).unwrap());
    paths
}

#[test]
fn route_pack_selection_and_nested_roundtrip() {
    let mut a = routed_gradient();
    let initial = a.doc.clone();
    a.action(Action::Pack).unwrap();
    let packed = a.doc.clone();
    assert_eq!(
        route_positions(a.g()),
        [vec![[280., 370.]], vec![[284., 110.]], vec![[899., 200.]]]
    );
    let child = &subgraphs(&packed)[0];
    assert_eq!(
        route_positions(child),
        [vec![[525., 100.]], vec![[555., 307.]], vec![[840., 80.]]]
    );
    a.action(Action::Unpack).unwrap();
    assert!(subgraphs(&a.doc).is_empty());
    assert_eq!(route_positions(a.g()), route_positions(&initial));
    assert_eq!(a.canvas.points.len(), 3);
    a.history(false);
    assert_eq!(a.doc, packed);
    a.history(false);
    assert_eq!(a.doc, initial);
    a.history(true);
    a.action(Action::Open(4)).unwrap();
    a.canvas.selected = vec![0];
    a.canvas.points = [4].into();
    a.action(Action::Pack).unwrap();
    let deep = subgraphs(&a.doc).last().unwrap();
    assert_eq!(route_positions(deep), [vec![[555., 307.]]]);
    a.action(Action::Unpack).unwrap();
    assert_eq!(route_positions(a.g()), route_positions(child));
    a.back();
    a.action(Action::Unpack).unwrap();
    assert_eq!(route_positions(a.g()), route_positions(&initial));
}

#[test]
fn route_shared_prefix_and_unpacked_instance_offset() {
    use crate::routes::{Piece, Routes};
    let (_, mut a) = setup();
    let seg = Piece { edge: 1, end: None };
    a.action(Action::Bend(seg, pos2(283., 90.))).unwrap();
    a.action(Action::Branch(
        Piece {
            edge: 1,
            end: Some(1),
        },
        true,
        (Some(4), 1),
    ))
    .unwrap();
    for (edge, y) in [(1, 132.), (4, 197.)] {
        a.action(Action::Bend(Piece { edge, end: None }, pos2(480., y)))
            .unwrap();
    }
    a.canvas.points.clear();
    a.canvas.selected = vec![3, 4];
    a.action(Action::Pack).unwrap();
    let child = &subgraphs(&a.doc)[0];
    assert_eq!(list(&child["inputs"]).len(), 2);
    assert_eq!(
        route_positions(child),
        [vec![[480., 132.]], vec![[480., 197.]]]
    );
    assert_eq!(route_positions(a.g()), [vec![[283., 90.]]]);
    // 多个实例共用模板。只平移正在展开的副本，父图的共享前缀不应随之移动。
    let fragment = crate::clipboard::copy(&a.doc, &[4]).unwrap().to_string();
    (a.doc, _) = crate::clipboard::paste(&a.doc, None, &fragment, None).unwrap();
    let mut def = subgraphs(&a.doc)[0].clone();
    a.canvas.selected = vec![4];
    a.action(Action::Move(vec2(33., -16.))).unwrap();
    a.action(Action::Unpack).unwrap();
    // 节点、边计数器与主图同步。除了这两个计数器，模板的其余字段都须保持原样。
    def["state"]["lastNodeId"] = a.doc["last_node_id"].clone();
    def["state"]["lastLinkId"] = a.doc["last_link_id"].clone();
    assert_eq!(subgraphs(&a.doc)[0], def);
    assert_eq!(
        route_positions(a.g()),
        [
            vec![[283., 90.], [513., 116.]],
            vec![[283., 90.], [513., 181.]]
        ]
    );
    let r = Routes::read(a.g()).unwrap();
    assert_eq!(r.points.len(), 3);
    assert_eq!(list(&r.points[0]["linkIds"]).len(), 2);
    assert!(r.points[1]["id"].as_u64().unwrap() > 3);
}

#[test]
fn route_mixed_selection_drag_delete_and_pack() {
    let ctx = Context::default();
    let mut a = routed_gradient();
    a.canvas.cancel_drag();
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let before = a.doc.clone();
    let node = point(&a, 405., 392.);
    let at = point(&a, 555., 307.);
    gesture(&ctx, &mut a, node, node);
    tick(
        &ctx,
        &mut a,
        vec![Input::ModifiersChanged(Modifiers::SHIFT)],
    );
    gesture(&ctx, &mut a, at, at);
    tick(&ctx, &mut a, vec![Input::ModifiersChanged(Modifiers::NONE)]);
    assert_eq!(a.canvas.selected, [3]);
    assert_eq!(a.canvas.points, std::collections::HashSet::from([4]));
    gesture(&ctx, &mut a, at, at + vec2(21., 17.));
    let n = pair(&a.doc["nodes"][3]["pos"]);
    let p = pair(&a.doc["extra"]["reroutes"][3]["pos"]);
    assert!(n[0] > 312.);
    assert!((p[0] - n[0] - 243.).abs() < 0.001);
    assert!((p[1] - n[1] + 98.).abs() < 0.001);
    a.history(false);
    assert_eq!(a.doc, before);
    // 与 LiteGraph 一致，空白处按 Ctrl 拖动才是框选，按 Shift 拖动会平移视口。
    tick(
        &ctx,
        &mut a,
        vec![Input::ModifiersChanged(
            Modifiers::COMMAND | Modifiers::CTRL,
        )],
    );
    let start = point(&a, 310., 70.);
    let end = point(&a, 874., 570.);
    gesture(&ctx, &mut a, start, end);
    tick(&ctx, &mut a, vec![Input::ModifiersChanged(Modifiers::NONE)]);
    assert_eq!(a.canvas.selected, [3, 4]);
    assert_eq!(a.canvas.points, std::collections::HashSet::from([3, 4, 5]));
    find_shortcut(&ctx, &mut a, Key::G, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(route_positions(&subgraphs(&a.doc)[0]).len(), 3);
    a.history(false);
    assert_eq!(a.doc, before);
    a.canvas.selected = vec![3];
    a.canvas.points = [2, 3].into();
    a.action(Action::Delete).unwrap();
    assert_eq!(list(&a.doc["nodes"]).len(), 5);
    // 原版删除羽化节点时，创建遮罩直连合成节点。保留输入点 1 和无关边
    // 的两个点，选中的 2、3 与原输出边专有的 4 都应消失。
    assert_eq!(
        route_positions(a.g()),
        [vec![[280., 370.]], vec![[840., 80.], [899., 200.]]]
    );
    let routes = crate::routes::Routes::read(a.g()).unwrap();
    let index = routes.paths.iter().position(|p| p == &[1]).unwrap();
    let edge = &a.g()["links"][index];
    assert_eq!(&list(edge)[1..], list(&json!([3, 0, 5, 2, "MASK"])));
    a.history(false);
    assert_eq!(a.doc, before);
}

#[test]
fn route_unknown_metadata_blocks_migration_without_mutation() {
    let mut a = routed_gradient();
    a.doc["extra"]["linkExtensions"][0]["custom"] = json!(42);
    let before = a.doc.clone();
    let undo = a.undo.len();
    assert!(a.action(Action::Pack).is_err());
    assert_eq!(a.doc, before);
    assert_eq!(a.undo.len(), undo);
    let mut b = routed_gradient();
    b.action(Action::Pack).unwrap();
    b.doc["definitions"]["subgraphs"][0]["links"][0]["other"] = json!(42);
    let before = b.doc.clone();
    assert!(b.action(Action::Unpack).is_err());
    assert_eq!(b.doc, before);
}

#[test]
fn route_output_fanout_keeps_common_path() {
    use crate::routes::{Piece, Routes};
    let mut a = routed_gradient();
    // 第二个预览从出线中间分支，靠近上游的点应只在子图内出现一次。
    let data = crate::clipboard::copy(a.g(), &[5]).unwrap().to_string();
    (a.doc, _) = crate::clipboard::paste(&a.doc, None, &data, None).unwrap();
    a.action(Action::Branch(
        Piece {
            edge: 4,
            end: Some(5),
        },
        true,
        (Some(6), 0),
    ))
    .unwrap();
    a.canvas.points = [3, 4, 5].into();
    a.canvas.selected = vec![3, 4];
    let paths = route_positions(a.g());
    a.action(Action::Pack).unwrap();
    assert_eq!(list(&subgraphs(&a.doc)[0]["outputs"]).len(), 1);
    assert_eq!(list(&a.doc["nodes"][5]["outputs"][0]["links"]).len(), 2);
    a.action(Action::Unpack).unwrap();
    assert_eq!(paths, route_positions(a.g()));
    let routes = Routes::read(a.g()).unwrap();
    assert_eq!(routes.points.len(), 6);
    assert_eq!(
        routes
            .points
            .iter()
            .filter(|p| list(&p["linkIds"]).len() == 2)
            .count(),
        1
    );
}

fn mask_pixels(app: &App) -> image::RgbaImage {
    let bytes = app.mask.as_ref().unwrap().export().png().unwrap();
    image::load_from_memory(&bytes).unwrap().into_rgba8()
}

#[test]
fn mask_layers_shortcuts_sampling_visibility_and_history() {
    let (ctx, mut app) = setup();
    let src = image::RgbaImage::from_fn(400, 200, |x, _| image::Rgba([x as u8, 120, 220, 0]));
    app.mask = Some(Box::new(mask::Editor::new(src.clone(), V::Null, None)));
    tick(&ctx, &mut app, vec![]);
    let target = app.take_blit().unwrap().target;
    let pos = target.center();
    find_shortcut(&ctx, &mut app, Key::P, Modifiers::NONE);
    gesture(&ctx, &mut app, pos, pos);
    assert_eq!(mask_pixels(&app).get_pixel(200, 100).0, [255, 76, 82, 0]);
    let painted = mask_pixels(&app);
    // 隐藏层仅改变像素预览，导出仍保留已经绘制的 RGB。
    let eye = pos2(28., 138.);
    let center = |a: &mut App| a.take_blit().unwrap().image.pixels()[100 * 400 + 200];
    let shown = center(&mut app);
    gesture(&ctx, &mut app, eye, eye);
    assert_ne!(center(&mut app), shown);
    assert_eq!(mask_pixels(&app), painted);
    gesture(&ctx, &mut app, eye, eye);
    assert_eq!(center(&mut app), shown);
    let at = target.min + vec2(0.125 * target.width(), 0.5 * target.height());
    let alt = |pressed| Input::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::ALT,
    };
    tick(
        &ctx,
        &mut app,
        vec![Input::PointerMoved(at), alt(true), alt(false)],
    );
    assert_eq!(mask_pixels(&app), painted);
    gesture(&ctx, &mut app, pos, pos);
    assert_eq!(
        mask_pixels(&app).get_pixel(200, 100),
        src.get_pixel(50, 100)
    );
    find_shortcut(&ctx, &mut app, Key::Z, Modifiers::COMMAND);
    assert_eq!(mask_pixels(&app), painted);
    find_shortcut(&ctx, &mut app, Key::Z, Modifiers::COMMAND);
    assert_eq!(mask_pixels(&app), src);
    find_shortcut(&ctx, &mut app, Key::Y, Modifiers::COMMAND);
    assert_eq!(mask_pixels(&app), painted);
}

/// 点击字段实际可见的文本部分，不绕过 egui 的焦点和指针路由。
fn inline_click(ctx: &Context, a: &mut App, node: usize, slot: usize) {
    let field = a
        .canvas
        .fields
        .iter()
        .find(|f| f.node == node && f.slot == slot)
        .unwrap();
    let at = field.rect.center();
    gesture(ctx, a, at, at);
    assert!(
        a.inline.is_some(),
        "没有在画布内激活第 {slot} 行，选中 {:?}",
        a.canvas.selected
    );
    assert!(ctx.egui_wants_keyboard_input());
}

/// 提升文本夹在两个数值行之间。折叠未接线插槽或收到内部预览时，正文
/// 仍应可编辑，文字和预览的点击区域互不覆盖。
#[test]
fn boundary_inline_with_preview() -> Result<()> {
    for compact in [false, true] {
        let mut doc = parse(include_str!("../examples/boundary-fields.json"))?;
        let host = &mut doc["nodes"][1];
        if compact {
            host["inputs"].as_array_mut().unwrap().truncate(1);
        }
        host["properties"]["previewExposures"] = json!([{"name":"test","sourceNodeId":"6","sourcePreviewName":"$$canvas-image-preview"}]);
        let ctx = Context::default();
        let mut a = App::new(doc.clone(), None, String::new());
        a.gallery.live(
            &ctx,
            "2:6".into(),
            egui::ColorImage::filled([200, 80], C::BLUE),
        );
        for _ in 0..3 {
            tick(&ctx, &mut a, vec![]);
        }
        let geometry = a.geometry.as_ref().unwrap();
        assert_eq!(geometry.exposed[&1], ["2:6"]);
        let text = a
            .canvas
            .fields
            .iter()
            .find(|f| f.node == 1 && f.slot == 1)
            .unwrap();
        let bottom = point(&a, 0., geometry.rects[1].bottom()).y;
        assert!(bottom > text.rect.bottom() + 80. * a.canvas.zoom);
        inline_click(&ctx, &mut a, 1, 1);
        find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
        let body = "画幅说明\n修改后的第二行";
        tick(&ctx, &mut a, vec![Input::Paste(body.into())]);
        find_shortcut(&ctx, &mut a, Key::Escape, Modifiers::NONE);
        let n = &a.doc["nodes"][1];
        assert_eq!(n["widgets_values"], json!([448, body, 256]));
        assert_eq!(
            n["widgets_values_named"],
            json!({"width":448,"height":256,"value":body})
        );
        find_shortcut(&ctx, &mut a, Key::Z, Modifiers::COMMAND);
        assert_eq!(a.doc, doc);
    }
    Ok(())
}

fn inline_fixture() -> (Context, App) {
    let ctx = Context::default();
    let mut doc = parse(PROMPT_LIST).unwrap();
    for n in &mut doc["nodes"].as_array_mut().unwrap()[..2] {
        n["widgets_values_named"] = json!({"private":42});
        prompt::sync_named(n, &V::Null);
    }
    let mut a = App::new(doc, None, String::new());
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    (ctx, a)
}

/// 用预览里已经排版的字符位置点击自动折行后的文字，验证首次聚焦时的
/// 光标和后续编辑器共享同一份字号规则。测试不依赖某一台机器的字形宽度。
#[test]
fn inline_fractional_zoom_wrapped_cursor() {
    let body = "ZoomTest wrapped text ".repeat(4);
    let mut doc = parse(PROMPT_LIST).unwrap();
    doc["nodes"][0]["widgets_values"][0] = json!(body);
    let mut a = App::new(doc, None, String::new());
    a.canvas.fit = false;
    a.canvas.zoom = 1.037;
    a.canvas.offset = vec2(320., 180.);
    let ctx = Context::default();
    let frame = |a: &mut App, events| {
        let mut raw = RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            ..Default::default()
        };
        raw.viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(1.5);
        let mut out = ctx.run_ui(raw, |ui| a.ui(ui));
        out.textures_delta.clear();
        out.shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) if t.galley.text() == body => Some(t),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    frame(&mut a, vec![]);
    let before = frame(&mut a, vec![]);
    let [preview] = before.as_slice() else {
        panic!("应有且只有一段预览")
    };
    assert!(preview.galley.rows.len() >= 2);
    let i = preview.galley.rows[0].glyphs.len() + 3;
    let at = preview.pos
        + preview
            .galley
            .pos_from_cursor(egui::text::CCursor::new(i))
            .center()
            .to_vec2();
    let button = |pressed| Input::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(&mut a, vec![Input::PointerMoved(at), button(true)]);
    frame(&mut a, vec![button(false)]);
    assert!(a.inline.is_some());
    let active = frame(&mut a, vec![]);
    let [edit] = active.as_slice() else {
        panic!("编辑时不应重复绘制预览")
    };
    assert_eq!(
        preview.galley.job.sections[0].format.font_id,
        edit.galley.job.sections[0].format.font_id
    );
    assert_eq!(
        preview.galley.rows[0].glyphs.len(),
        edit.galley.rows[0].glyphs.len()
    );
    frame(&mut a, vec![Input::Text("海".into())]);
    // 原文全是 ASCII，因此 egui 字符下标也恰好是此处的字节下标。
    let mut expected = body;
    expected.insert(i, '海');
    assert_eq!(a.doc["nodes"][0]["widgets_values"][0], expected);
}

#[test]
fn inline_fifth_prompt_unicode_weight_focus_and_document_history() {
    let (ctx, mut a) = inline_fixture();
    inline_click(&ctx, &mut a, 1, 4);
    assert_eq!(a.doc, a.saved);
    find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
    tick(&ctx, &mut a, vec![Input::Paste("海风 🪶".into())]);
    find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
    find_shortcut(&ctx, &mut a, Key::ArrowUp, Modifiers::COMMAND);
    assert_eq!(a.doc["nodes"][1]["widgets_values"][4], "(海风 🪶:1.05)");
    find_shortcut(&ctx, &mut a, Key::ArrowUp, Modifiers::COMMAND);
    assert_eq!(
        a.doc["nodes"][1]["widgets_values_named"]["prompt_5"],
        "(海风 🪶:1.1)"
    );
    find_shortcut(&ctx, &mut a, Key::ArrowDown, Modifiers::COMMAND);
    find_shortcut(&ctx, &mut a, Key::ArrowDown, Modifiers::COMMAND);
    assert_eq!(a.doc["nodes"][1]["widgets_values"][4], "海风 🪶");
    assert_eq!(a.doc["nodes"][1]["widgets_values_named"]["private"], 42);
    assert_eq!(
        a.doc["nodes"][1]["widgets_values"][3],
        a.saved["nodes"][1]["widgets_values"][3]
    );
    assert_eq!(a.doc["nodes"][0], a.saved["nodes"][0]);
    assert_eq!(a.undo.len(), 1);
    let edited = a.doc.clone();
    find_shortcut(&ctx, &mut a, Key::Escape, Modifiers::NONE);
    assert!(a.inline.is_none() && a.widget.is_none());
    find_shortcut(&ctx, &mut a, Key::Z, Modifiers::COMMAND);
    assert_eq!(a.doc, a.saved);
    find_shortcut(&ctx, &mut a, Key::Y, Modifiers::COMMAND);
    assert_eq!(a.doc, edited);
}

#[test]
fn inline_multiline_scroll_switch_and_save_same_frame() {
    let (ctx, mut a) = inline_fixture();
    inline_click(&ctx, &mut a, 0, 0);
    find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
    let text = "按字符换行，clouds☁\n".repeat(170);
    tick(&ctx, &mut a, vec![Input::Paste(text.clone())]);
    assert_eq!(
        a.doc["nodes"][0]["widgets_values"][0]
            .as_str()
            .unwrap()
            .len(),
        text.len()
    );
    let zoom = a.canvas.zoom;
    tick(
        &ctx,
        &mut a,
        vec![Input::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0., 1.),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        }],
    );
    for _ in 0..10 {
        tick(&ctx, &mut a, vec![]);
    }
    assert_eq!(zoom, a.canvas.zoom);
    inline_click(&ctx, &mut a, 0, 1);
    find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("文本.json");
    a.path = Some(path.clone());
    tick(
        &ctx,
        &mut a,
        vec![
            Input::Text("首行".into()),
            Input::Key {
                key: Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            },
        ],
    );
    assert_eq!(load(&path).unwrap(), a.doc);
    assert_eq!(a.doc["nodes"][0]["widgets_values"][1], "首行");
    assert_eq!(a.doc["nodes"][0]["widgets_values"][0], text);
    assert_eq!(a.undo.len(), 2);
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    tick(&ctx, &mut a, vec![Input::Text("末行".into())]);
    assert_eq!(a.doc["nodes"][0]["widgets_values"][1], "首行\n末行");
    assert_eq!(a.undo.len(), 3, "保存前后应能分别撤销");
    let blank = pos2(15., 70.);
    gesture(&ctx, &mut a, blank, blank);
    assert!(a.inline.is_none());
    a.history(false);
    assert_eq!(a.doc, a.saved);
}

/// 多行表单缩到原版下限后，正文仍能点击。第二项若被上游驱动则不注册编辑框。
#[test]
fn port_layout_multiline_edit() {
    let (ctx, mut a) = setup();
    a.doc["nodes"] = json!([{"type":"RegexReplace","pos":[0,0],"id":1,"size":[400,80],
        "inputs":(["string","regex_pattern","replace","case_insensitive","multiline","dotall","count"]
            .map(|name|json!({"name":name,"type":"STRING","widget":{"name":name}}))),
        "outputs":[{"name":"STRING"}],"widgets_values":["hello","^h","H",true,false,false,0]}]);
    a.doc["links"] = json!([]);
    a.canvas.offset = vec2(200., 200.);
    a.canvas.zoom = 1.;
    a.invalidate();
    tick(&ctx, &mut a, vec![]);
    let original = a.doc.clone();
    assert_eq!(a.canvas.fields.len(), 3);
    assert!(a.canvas.fields[1].structured);
    assert_eq!(
        a.canvas.fields[2].rect.top() - a.canvas.fields[0].rect.top(),
        100.
    );
    inline_click(&ctx, &mut a, 0, 1);
    find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
    tick(&ctx, &mut a, vec![Input::Paste("^(甲|乙)".into())]);
    assert_eq!(a.doc["nodes"][0]["widgets_values"][1], "^(甲|乙)");
    let outside = point(&a, 510., 170.);
    gesture(&ctx, &mut a, outside, outside);
    a.history(false);
    assert_eq!(a.doc, original);
    a.doc["nodes"][0]["inputs"][1]["link"] = json!(99);
    a.invalidate();
    tick(&ctx, &mut a, vec![]);
    assert_eq!(
        a.canvas.fields.iter().map(|f| f.slot).collect::<Vec<_>>(),
        [0, 2]
    );
}

/// 仅提交内置的文本示例。两个上游连接必须压过本地空字符串，
/// 并在 CPU 画布中展示后端实际返回的结果，避免只验证静态控件坐标。
#[test]
#[ignore = "需要隔离的 ComfyUI CPU 服务"]
fn text_layout_backend() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base.starts_with("http://127.0.0.1:"), "需要本机隔离服务");
    let doc = parse(include_str!("../examples/text-layout.json"))?;
    let mut app = App::new(doc.clone(), None, base.clone());
    let mut cpu = crate::native::Cpu::new();
    #[cfg(all(windows, feature = "metrics"))]
    let mut meter = crate::metrics::Meter::new()?;
    app.catalog = backend::catalog(&base)?;
    let prompt = prompt::compile(&doc, &app.catalog)?;
    cpu.snapshot(&mut app, None)?;
    let done = backend::execute(&base, &doc, &prompt, |event| app.event(&cpu.ctx, event))?;
    app.event(&cpu.ctx, done);
    assert_eq!(
        app.gallery.text["4"],
        "雨后，渔火亮起。 / 海面上，渔火的倒影随波荡漾。"
    );
    let path = std::env::var_os("BETTER_CUI_TEXT_CAPTURE").map(PathBuf::from);
    cpu.snapshot(&mut app, path.as_deref())?;
    let start = app.canvas.offset;
    for i in 0..40 {
        app.canvas.offset = start + vec2(i as f32, 0.);
        cpu.snapshot(&mut app, None)?;
        #[cfg(all(windows, feature = "metrics"))]
        meter.sample()?;
    }
    #[cfg(all(windows, feature = "metrics"))]
    meter.report()?;
    assert_eq!(app.doc, doc);
    println!("text_layout_backend nodes=4 linked=2 replacements=2 preview=match unchanged=true");
    Ok(())
}

#[test]
fn inline_linked_text_and_reordered_object() {
    let (ctx, mut a) = inline_fixture();
    let node = &mut a.doc["nodes"][0];
    node["widgets_values"] =
        json!({"prompt_5":"最后","prompt_1":"一","prompt_2":"二","prompt_3":"三","prompt_4":"四"});
    node["inputs"] =
        json!([{"name":"prompt_1","widget":{"name":"prompt_1"},"type":"STRING","link":7}]);
    a.invalidate();
    tick(&ctx, &mut a, vec![]);
    assert!(!a.canvas.fields.iter().any(|f| f.node == 0 && f.slot == 1));
    inline_click(&ctx, &mut a, 0, 0);
    find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
    tick(&ctx, &mut a, vec![Input::Text("改第五段".into())]);
    assert_eq!(a.doc["nodes"][0]["widgets_values"]["prompt_5"], "改第五段");
    assert_eq!(a.doc["nodes"][0]["widgets_values"]["prompt_1"], "一");
    assert_eq!(
        a.doc["nodes"][0]["widgets_values_named"]["prompt_5"],
        "改第五段"
    );
}

#[test]
fn inline_ime_cancel_commit_and_connected_fields() {
    use egui::ImeEvent;
    let preedit = |s: &str| {
        Input::Ime(ImeEvent::Preedit {
            text: s.into(),
            active_range_chars: None,
        })
    };
    for (class, field) in [
        ("CLIPTextEncode", "text"),
        ("Note", "text"),
        ("MarkdownNote", "text"),
        ("PrimitiveStringMultiline", "value"),
        ("TextToList", "text"),
    ] {
        let ctx = Context::default();
        let values = if class == "TextToList" {
            json!(["原文", ","])
        } else {
            json!(["原文"])
        };
        let mut a = App::new(
            json!({"version":0.4,"nodes":[{"id":1,"type":class,"pos":[0,0],"size":[480,350],"widgets_values":values,"inputs":[],"outputs":[]}],"links":[]}),
            None,
            String::new(),
        );
        for _ in 0..3 {
            tick(&ctx, &mut a, vec![]);
        }
        inline_click(&ctx, &mut a, 0, 0);
        find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
        let original = a.doc.clone();
        tick(&ctx, &mut a, vec![preedit("pin")]);
        tick(&ctx, &mut a, vec![preedit("")]);
        assert_eq!(a.doc, original, "{class}");
        tick(&ctx, &mut a, vec![preedit("shan")]);
        tick(&ctx, &mut a, vec![preedit("shanhai")]);
        assert_eq!(a.doc, original, "{class}");
        assert!(a.undo.is_empty());
        tick(
            &ctx,
            &mut a,
            vec![preedit(""), Input::Ime(ImeEvent::Commit("山海".into()))],
        );
        assert_eq!(a.doc["nodes"][0]["widgets_values"][0], "山海", "{class}");
        tick(&ctx, &mut a, vec![]);
        find_shortcut(&ctx, &mut a, Key::Z, Modifiers::COMMAND);
        assert_eq!(a.doc, original, "{class}");
        assert_eq!(a.undo.len(), 1);
        // 编辑期间连接输入，旧的命中区域也不能重新打开参数窗。
        let at = a.canvas.fields[0].rect.center();
        a.doc["nodes"][0]["inputs"] =
            json!([{"name":field,"type":"STRING","widget":{"name":field},"link":7}]);
        a.invalidate();
        tick(&ctx, &mut a, vec![]);
        assert!(a.inline.is_none() && a.widget.is_none(), "{class}");
        gesture(&ctx, &mut a, at, at);
        assert!(a.inline.is_none() && a.widget.is_none(), "{class}");
        assert_eq!(a.doc["nodes"][0]["widgets_values"], values);
    }
}

/// 可选的本地工作流回归。抽取控件时保留真实节点、插槽和扩展字段，只将副本
/// 展开并移到可操作的尺寸。原图的几何、遮挡与渲染由 --probe-dir 独立覆盖。
#[test]
fn inline_local_workflow_controls() -> Result<()> {
    let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let (mut files, mut controls, mut connected, mut edited) = (0, 0, 0, 0);
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = parse(&std::fs::read_to_string(path)?)?;
        files += 1;
        for graph in std::iter::once(&doc).chain(subgraphs(&doc)) {
            for original in list(&graph["nodes"]) {
                let count = match text(&original["type"]) {
                    crate::h3::MANIFEST => 1,
                    crate::saved_widgets::INSTRUCT => 2,
                    crate::loop_video::REF | crate::loop_video::TIMELINE => 1,
                    extensions::PROMPTS => 5,
                    crate::multiline::EXPAND | crate::multiline::CAPTION => 2,
                    crate::multiline::TAGGER
                    | crate::multiline::JSON_PAGE
                    | crate::impact::WL
                    | crate::impact::DETAIL => 1,
                    "CLIPTextEncode"
                    | "Note"
                    | "MarkdownNote"
                    | "PrimitiveStringMultiline"
                    | "TextToList" => 1,
                    _ => continue,
                };
                let mut n = original.clone();
                n["size"] = json!([520, 560]);
                n["pos"] = json!([0, 0]);
                n["flags"]["collapsed"] = json!(false);
                let keys = prompt::names(&n, crate::controls::editor_meta(&n, &V::Null));
                let ctx = Context::default();
                let mut a = App::new(
                    json!({"version":0.4,"nodes":[n],"links":[]}),
                    None,
                    String::new(),
                );
                for _ in 0..3 {
                    tick(&ctx, &mut a, vec![]);
                }
                let before = a.doc.clone();
                controls += 1;
                for index in 0..count {
                    let name = match text(&n["type"]) {
                        crate::loop_video::REF => "prompt".to_owned(),
                        crate::loop_video::TIMELINE => "timeline".to_owned(),
                        extensions::PROMPTS => format!("prompt_{}", index + 1),
                        crate::multiline::EXPAND | crate::multiline::CAPTION => {
                            ["custom_rule_content", "user_prompt"][index].to_owned()
                        }
                        crate::multiline::TAGGER => "exclude_tags".to_owned(),
                        crate::h3::MANIFEST => "manifest_json".to_owned(),
                        crate::saved_widgets::INSTRUCT => {
                            ["custom_prompt", "system_prompt"][index].to_owned()
                        }
                        crate::multiline::JSON_PAGE => "json_text".to_owned(),
                        crate::impact::WL => "positive".to_owned(),
                        crate::impact::DETAIL => "wildcard".to_owned(),
                        "PrimitiveStringMultiline" => "value".to_owned(),
                        _ => "text".to_owned(),
                    };
                    let Some(slot) = keys.iter().position(|k| k == &name) else {
                        anyhow::bail!("控件 {controls} 缺少 {name}")
                    };
                    if list(&n["inputs"]).iter().any(|p| {
                        !p["link"].is_null() && (p["name"] == name || p["widget"]["name"] == name)
                    }) {
                        assert!(!a.canvas.fields.iter().any(|f| f.slot == slot));
                        connected += 1;
                        continue;
                    }
                    inline_click(&ctx, &mut a, 0, slot);
                    find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
                    tick(&ctx, &mut a, vec![Input::Paste("中文测试🌲".into())]);
                    let changed = &a.doc["nodes"][0];
                    let values = &changed["widgets_values"];
                    let get = |data: &V| {
                        if data.is_object() {
                            data[&name].clone()
                        } else {
                            data[slot].clone()
                        }
                    };
                    // 避免断言失败时把工作流私有内容写到日志。
                    assert!(get(values) == "中文测试🌲", "控件 {controls} {name}");
                    if changed["widgets_values_named"].is_object() {
                        assert!(changed["widgets_values_named"][&name] == "中文测试🌲");
                    }
                    find_shortcut(&ctx, &mut a, Key::Escape, Modifiers::NONE);
                    find_shortcut(&ctx, &mut a, Key::Z, Modifiers::COMMAND);
                    assert!(a.doc == before, "控件 {controls} 撤销后工作流不一致");
                    tick(&ctx, &mut a, vec![]);
                    edited += 1;
                }
            }
        }
    }
    println!(
        "text_workflows={files} nodes={controls} connected={connected} paste_and_undo={edited}"
    );
    Ok(())
}

/// 必须显式安装独立 VHS 副本。测试只向回环服务发送内置渐变图和该图产生的短片。
#[test]
#[ignore = "需要 VideoHelperSuite 测试副本"]
fn vhs_upstream_outputs_and_reupload() -> Result<()> {
    let base = media_server();
    assert_eq!(base, "http://127.0.0.1:18189");
    let catalog = backend::catalog(&base)?;
    let meta = &catalog[crate::vhs::COMBINE];
    assert!(meta.is_object(), "未在测试服务中启用 VHS");
    let mut cpu = crate::native::Cpu::new();
    let ctx = cpu.ctx.clone();
    let mut doc = parse(include_str!("../examples/vhs.json"))?;
    let path = std::path::Path::new("target");
    // 与画布切换格式共用重建函数。每次编辑交给独立的原版浏览器对照。
    for (index, (fmt, ext)) in [
        ("video/h264-mp4", "mp4"),
        ("image/gif", "gif"),
        ("image/webp", "webp"),
        ("video/h264-mp4", "mp4"),
    ]
    .into_iter()
    .enumerate()
    {
        let node = doc["nodes"].as_array_mut().unwrap().last_mut().unwrap();
        let old = node.clone();
        node["widgets_values"]["format"] = json!(fmt);
        crate::vhs::changed(node, meta, &old)?;
        if index == 3 {
            node["widgets_values"]["crf"] = json!(21);
        }
        prompt::sync_named(node, meta);
        let compiled = prompt::compile(&doc, &catalog)?;
        let inputs = &compiled["13"]["inputs"];
        assert_eq!(inputs["format"], fmt);
        assert!(inputs.get("videopreview").is_none());
        assert_eq!(inputs.get("lossless").is_some(), index == 2);
        assert_eq!(inputs.get("crf").is_some(), index == 0 || index == 3);
        save(&doc, &path.join(format!("vhs-edit-{index}.json")))?;
        let mut a = App::new(doc.clone(), None, base.clone());
        a.start(true);
        drain_requests(&ctx, &mut a);
        assert!(a.status.starts_with("完成"), "{}", a.status);
        let src = a.gallery.nodes["13"][0].original.as_ref().unwrap().clone();
        let info = src.media.unwrap();
        assert_eq!(src.extension, ext);
        assert_eq!(info.size, [256, 160]);
        assert!(
            info.codec
                == if ext == "mp4" {
                    crate::media::Codec::OpenH264
                } else {
                    crate::media::Codec::Animation
                }
        );
        assert!((info.seconds - 1.).abs() < 0.01, "时长 {}", info.seconds);
        let file = path.join(format!("vhs-four.{ext}"));
        src.save(&file)?;
        let mut player = crate::media::Player::new(src.clone(), 640);
        player.toggle();
        let mut samples = vec![];
        for i in [3, 0, 2, 1, 3] {
            let previous = player.frame.clone();
            player.seek(i as f64 / 4.);
            let until = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                player.update(&ctx);
                assert!(player.error.is_empty(), "{}", player.error);
                if let Some(frame) = &player.frame
                    && previous
                        .as_ref()
                        .is_none_or(|old| !std::sync::Arc::ptr_eq(old, frame))
                {
                    samples.push([
                        frame[(8, 8)],
                        frame[(248, 8)],
                        frame[(8, 150)],
                        frame[(248, 150)],
                    ]);
                    break;
                }
                assert!(std::time::Instant::now() < until);
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        assert_eq!(samples[0], samples[4]);
        assert_eq!(
            samples
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            4
        );
        if ext != "mp4" {
            let until = std::time::Instant::now() + Duration::from_secs(5);
            while a.gallery.hover_frames < 2 {
                a.gallery.hover_video(&ctx, Some(("13".into(), 0)));
                assert!(std::time::Instant::now() < until, "动图悬停无响应");
                std::thread::sleep(Duration::from_millis(12));
            }
        }
        println!(
            "vhs_output={fmt} frames=4 seeks=5 repeat=match hover={}",
            a.gallery.hover_frames
        );
    }
    let mut graph = json!({"nodes":[],"links":[],"version":0.4});
    for (class, pos, size) in [
        (crate::vhs::LOAD, [0., 0.], [350, 610]),
        ("VHS_VideoInfoLoaded", [446., 44.], [268, 181]),
        (crate::vhs::COMBINE, [836., 8.], [393, 610]),
    ] {
        let mut n = prompt::create(class, &catalog[class], pos);
        n["size"] = json!(size);
        n["title"] = json!(match class {
            crate::vhs::LOAD => "载入短片",
            crate::vhs::COMBINE => "重新合成 · H.264",
            _ => "读取帧率",
        });
        insert(&mut graph, n)?;
    }
    let n = &mut graph["nodes"][2];
    let old = n.clone();
    n["widgets_values"]["format"] = json!("video/h264-mp4");
    n["widgets_values"]["save_output"] = json!(false);
    n["widgets_values"]["filename_prefix"] = json!("Better-CUI/vhs-upload");
    crate::vhs::changed(n, meta, &old)?;
    connect(&mut graph, (0, 3), (1, 0))?;
    connect(&mut graph, (0, 0), (2, 0))?;
    let slot = list(&graph["nodes"][2]["inputs"])
        .iter()
        .position(|p| p["name"] == "frame_rate")
        .unwrap();
    connect(&mut graph, (1, 0), (2, slot))?;
    let mut a = App::new(graph, None, base.clone());
    let upload = crate::upload::media(
        &base,
        &path.join("vhs-four.mp4"),
        None,
        a.doc["nodes"][0].clone(),
    )?;
    a.event(&ctx, upload);
    save(&a.doc, &path.join("vhs-upload.json"))?;
    a.start(true);
    drain_requests(&ctx, &mut a);
    assert!(a.status.starts_with("完成"), "{}", a.status);
    let movie = a.gallery.nodes["3"][0].original.as_ref().unwrap();
    let info = movie.media.unwrap();
    assert!((info.fps - 4.).abs() < 0.01 && (info.seconds - 1.).abs() < 0.01);
    println!("vhs_uploaded=mp4 reencoded=mp4 fps={} frames=4", info.fps);
    cpu.snapshot(&mut a, Some(&path.join("vhs-reencode.png")))?;
    Ok(())
}

/// 在真实键盘输入路径检查插件过滤，跳到共享定义后的编辑与撤销不可复用旧索引。
#[test]
fn finder_missing_plugins_refresh_and_undo() {
    let (ctx, mut app) = setup();
    app.canvas.selected = vec![3, 4];
    app.action(Action::Pack).unwrap();
    let node = &mut app.doc["definitions"]["subgraphs"][0]["nodes"][0];
    node["type"] = json!("NotRegistered");
    node["properties"] = json!({"cnr_id":"", "aux_id":"tools/Example","ver":"1.3"});
    let id = node["id"].clone();
    let packed = app.doc.clone();
    let mut catalog = json!({"EmptyImage":{},"SolidMask":{},"FeatherMask":{},"ImageCompositeMasked":{},"PreviewImage":{"output_node":true}});
    app.event(&ctx, Event::Catalog(catalog.clone()));
    assert_eq!(app.report().required.len(), 1);
    find_shortcut(
        &ctx,
        &mut app,
        Key::F,
        Modifiers::COMMAND | Modifiers::SHIFT,
    );
    tick(
        &ctx,
        &mut app,
        vec![Input::Text("tools/example 1.3 阻止".into())],
    );
    find_shortcut(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    tick(&ctx, &mut app, vec![]);
    assert_eq!(app.sub, Some(0));
    assert_eq!(app.g()["nodes"][app.canvas.selected[0]]["id"], id);
    assert_eq!(app.doc, packed);
    app.checkpoint();
    app.edit()["nodes"][0]["mode"] = json!(2);
    assert!(app.report().required.is_empty());
    assert_eq!(app.report().issues.len(), 1);
    app.history(false);
    assert_eq!(app.report().required.len(), 1);
    app.find_missing();
    catalog["NotRegistered"] = json!({});
    app.event(&ctx, Event::Catalog(catalog));
    assert!(app.finder.is_none() && app.report().issues.is_empty());
    assert_eq!(app.doc, packed);
}

/// 真实点击单独触发端口更新。上游序列化的按钮占位不会变成第四个字符串输入。
#[test]
fn kj_button_click_and_undo() {
    let (ctx, mut app) = setup();
    let n = json!({"id":1,"type":"JoinStringMulti","pos":[40,60],"size":[300,180],
        "inputs":[{"name":"string_1","type":"STRING"},{"name":"string_2","type":"STRING"}],
        "outputs":[{"name":"string","type":"STRING","links":[]}],"widgets_values":[4," ",false,null]});
    app.add_document(json!({"version":0.4,"nodes":[n],"links":[]}), None);
    let before = app.doc.clone();
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    let at = point(&app, 190., 60. + 16. + 22. * 5.);
    gesture(&ctx, &mut app, at, at);
    let inputs = list(&app.g()["nodes"][0]["inputs"]);
    assert_eq!(inputs.len(), 4, "{}", app.status);
    assert_eq!(inputs[3]["name"], "string_4");
    let old = app.doc.clone();
    app.action(Action::UpdateInputs(0)).unwrap();
    assert_eq!(app.undo.len(), 1);
    app.history(false);
    assert_eq!(app.doc, before);
    app.history(true);
    assert_eq!(app.doc, old);
    app.doc["nodes"][0]["widgets_values"][0] = json!(1000000);
    assert!(app.action(Action::UpdateInputs(0)).is_err());
    assert_eq!(app.undo.len(), 1);
}

/// 两种边表中间插槽被删除时，后面的已连接控件要随之改号。保留边界、按钮和扩展字段。
#[test]
fn kj_shrink_reindexes_edges_and_boundary() {
    for version in [0.4, 1.0] {
        let mut g = json!({"version":version,"links":[],"inputNode":{"id":-10},"inputs":[{"type":"STRING","linkIds":[]}],
            "nodes":[{"id":1,"type":"JoinStringMulti","size":[260,200],"widgets_values":[2," ",false,null],
                "inputs":[{"name":"string_1","type":"STRING"},{"name":"string_2","type":"STRING"},
                    {"name":"string_3","type":"STRING"},{"name":"Update inputs","type":"*","widget":{"name":"Update inputs"}},
                    {"name":"delimiter","type":"STRING","widget":{"name":"delimiter"},"extra":99}]}]});
        for slot in [0, 2, 4] {
            wire(&mut g, (None, 0), (Some(0), slot)).unwrap();
        }
        let shrunk = crate::kj::update(&g, 0, &V::Null).unwrap().unwrap();
        verify_links(&shrunk).unwrap();
        assert_eq!(shrunk["nodes"][0]["inputs"][3]["extra"], 99);
        assert_eq!(shrunk["nodes"][0]["inputs"][2]["name"], crate::kj::BUTTON);
        assert_eq!(slot(&shrunk["links"][1], 4), 3);
        assert_eq!(list(&shrunk["inputs"][0]["linkIds"]).len(), 2);
        assert_eq!(list(&g["inputs"][0]["linkIds"]).len(), 3);
    }
}

/// 从目录构造所有多输入节点。用内置常量生成文字、像素、遮罩和条件，不加载模型。
/// 保存的都是合成图，交给原版浏览器逐项核对扩容和缩减后的执行图。
#[test]
#[ignore = "需要 stage_kj.py 隔离服务"]
fn kj_upstream_dynamic_inputs() -> Result<()> {
    let base = media_server();
    assert_eq!(base, "http://127.0.0.1:18189");
    let catalog = backend::catalog(&base)?;
    for (class, source, prefix) in [
        ("JoinStringMulti", "PrimitiveString", "string"),
        ("ImageBatchMulti", "EmptyImage", "image"),
        ("MaskBatchMulti", "SolidMask", "mask"),
        ("ImageAddMulti", "EmptyImage", "image"),
        ("CrossFadeImagesMulti", "EmptyImage", "image"),
        ("TransitionImagesMulti", "EmptyImage", "image"),
        ("ImageConcatMulti", "EmptyImage", "image"),
        (
            "ConditioningMultiCombine",
            "LotusConditioning",
            "conditioning",
        ),
    ] {
        let mut doc = json!({"nodes":[],"links":[],"version":0.4,"last_node_id":0,"last_link_id":0,"groups":[],"extra":{},"config":{}});
        let create = |k: &str, x, y| prompt::create(k, &catalog[k], [x, y]);
        for i in 0..3 {
            let mut n = create(source, 0., i as f32 * 225.);
            match source {
                "PrimitiveString" => n["widgets_values"] = json!([(["晨雾", "群山", "海岸"][i])]),
                "EmptyImage" => {
                    n["widgets_values"] = json!([96, 64, 1, ([0xff0000, 0x00ff00, 0x0000ff][i])])
                }
                "SolidMask" => n["widgets_values"] = json!([i as f32 * 0.5, 96, 64]),
                _ => n["title"] = json!("Lotus"),
            }
            insert(&mut doc, n)?;
        }
        let meta = &catalog[class];
        assert!(meta.is_object(), "缺少 {class}");
        let mut n = create(class, 365., 170.);
        n["widgets_values"][0] = json!(3);
        // 固定版本的默认值 1 导致上游分母为 0。保留创建默认值，再显式改为两帧过渡。
        if class == "CrossFadeImagesMulti" {
            assert_eq!(n["widgets_values"][2], 1);
            n["widgets_values"][2] = json!(2);
        }
        if prefix == "string" {
            n["widgets_values"][1] = json!(" · ");
        }
        insert(&mut doc, n)?;
        doc = crate::kj::update(&doc, 3, meta)?.unwrap();
        for i in 0..3 {
            let name = format!("{prefix}_{}", i + 1);
            let slot = list(&doc["nodes"][3]["inputs"])
                .iter()
                .position(|p| p["name"] == name)
                .unwrap();
            connect(&mut doc, (i, 0), (3, slot))?;
        }
        let mut last = 3;
        let mut output = 0;
        let mut sink = "PreviewImage";
        match class {
            "JoinStringMulti" => {
                let mut join = create("JoinStrings", 705., 170.);
                join["widgets_values"] = json!([" / "]);
                last = insert(&mut doc, join)?;
                connect(&mut doc, (3, 0), (last, 0))?;
                connect(&mut doc, (0, 0), (last, 1))?;
                sink = extensions::SHOW;
            }
            "ImageBatchMulti" => {
                let mut resize = create("ImageResizeKJv2", 710., 170.);
                assert_eq!(resize["widgets_values"][3], "stretch");
                resize["widgets_values"][0] = json!(48);
                resize["widgets_values"][1] = json!(32);
                last = insert(&mut doc, resize)?;
                connect(&mut doc, (3, 0), (last, 0))?;
            }
            "MaskBatchMulti" => {
                let mut convert = create("MaskToImage", 710., 170.);
                convert["title"] = json!("Mask to Image");
                last = insert(&mut doc, convert)?;
                connect(&mut doc, (3, 0), (last, 0))?;
            }
            "ConditioningMultiCombine" => {
                sink = "PreviewAny";
                output = 1;
            }
            "ImageConcatMulti" => assert_eq!(doc["nodes"][3]["outputs"][0]["type"], "IMAGE"),
            _ => {}
        }
        let mut preview = create(sink, if last == 3 { 730. } else { 1050. }, 170.);
        if sink == "PreviewAny" {
            preview["title"] = json!("Count");
        }
        let end = insert(&mut doc, preview)?;
        connect(&mut doc, (last, output), (end, 0))?;
        for count in [3, 2] {
            if count == 2 {
                doc["nodes"][3]["widgets_values"][0] = json!(2);
                doc = crate::kj::update(&doc, 3, meta)?.unwrap();
            }
            verify_links(&doc)?;
            let file = PathBuf::from(format!("target/kj-{class}-{count}.json"));
            save(&doc, &file)?;
            assert_eq!(load(&file)?, doc);
            let api = prompt::compile(&doc, &catalog)?;
            assert_eq!(api["4"]["inputs"].get(crate::kj::BUTTON), Some(&V::Null));
            let mut texts = vec![];
            let mut frames = vec![];
            // 留下实际返回值供窗口验证。只选两张合成工作流截图，不保留用户图像。
            let mut packets = Vec::new();
            backend::execute(&base, &doc, &api, |event| {
                match &event {
                    Event::Text(_, t) => texts.push(t.clone()),
                    Event::Output(_, img, _, _) => {
                        frames.push((img.resolution(), img.pixels()[0].to_array()))
                    }
                    _ => {}
                }
                if count == 3
                    && matches!(class, "JoinStringMulti" | "ImageBatchMulti")
                    && matches!(event, Event::Text(..) | Event::Output(..))
                {
                    packets.push(event);
                }
            })?;
            if !packets.is_empty() {
                let mut cpu = crate::native::Cpu::new();
                let mut view =
                    App::new(doc.clone(), Some(PathBuf::from("multi.json")), base.clone());
                view.event(&cpu.ctx, Event::Catalog(catalog.clone()));
                for packet in packets {
                    view.event(&cpu.ctx, packet);
                }
                cpu.snapshot(
                    &mut view,
                    Some(&PathBuf::from(format!("target/kj-{class}.png"))),
                )?;
            }
            let colors: Vec<_> = frames.iter().map(|f| f.1).collect();
            let primaries = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
            println!(
                "kj={class} inputs={count} frames={} text={}",
                frames.len(),
                texts.len()
            );
            match class {
                "JoinStringMulti" => assert_eq!(
                    texts,
                    [if count == 3 {
                        "晨雾 · 群山 · 海岸 / 晨雾"
                    } else {
                        "晨雾 · 群山 / 晨雾"
                    }]
                ),
                "ConditioningMultiCombine" => assert_eq!(texts, [count.to_string()]),
                "ImageBatchMulti" => {
                    assert_eq!(colors, primaries[..count]);
                    assert!(frames.iter().all(|f| f.0 == [48, 32]));
                }
                "MaskBatchMulti" => {
                    assert_eq!(frames.len(), count);
                    assert_eq!(colors[0], [0, 0, 0, 255]);
                    assert_eq!(colors[1], [127, 127, 127, 255]);
                }
                "ImageConcatMulti" => assert_eq!(frames[0].0, [96 * count, 64]),
                "ImageAddMulti" => {
                    assert_eq!(frames.len(), 1);
                    assert_eq!(colors[0][2], if count == 3 { 127 } else { 0 });
                }
                _ => {
                    assert_eq!(frames.len(), count + (count - 1) * 2);
                    assert_eq!(colors[0], primaries[0]);
                    assert_eq!(colors.last(), Some(&primaries[count - 1]));
                }
            }
        }
    }
    Ok(())
}

/// 只在内存副本试增一个空端口再删除。保护原有编号、按钮、连线和文件自带的扩展字段。
/// 端口数量增加可能要求更高的节点，因此几何尺寸与其余协议字段分开验证。
#[test]
fn kj_local_slot_roundtrip() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let mut total = 0;
    for file in std::fs::read_dir(dir)? {
        let path = file?.path();
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&path)?;
        for graph in std::iter::once(&doc).chain(subgraphs(&doc)) {
            for (idx, n) in list(&graph["nodes"]).iter().enumerate() {
                if !crate::kj::multi(text(&n["type"])) {
                    continue;
                }
                let mut copy = graph.clone();
                let count = n["widgets_values"][0].as_u64().context("数量格式不匹配")?;
                let node = &mut copy["nodes"][idx];
                node["widgets_values"][0] = json!(count + 1);
                prompt::sync_named(node, &V::Null);
                let mut expanded =
                    crate::kj::update(&copy, idx, &V::Null)?.context("未新增端口")?;
                let node = &mut expanded["nodes"][idx];
                ensure!(list(&node["inputs"]).len() == list(&n["inputs"]).len() + 1);
                node["widgets_values"][0] = json!(count);
                prompt::sync_named(node, &V::Null);
                let mut restored =
                    crate::kj::update(&expanded, idx, &V::Null)?.context("未移除端口")?;
                restored["nodes"][idx]["size"] = n["size"].clone();
                ensure!(restored == *graph, "实际节点回读差异");
                total += 1;
            }
        }
    }
    println!("kj_local_slot_roundtrip nodes={total}");
    Ok(())
}

#[test]
fn kj_concat_first_port_drives_output_only() {
    let mut graph = json!({"nodes":[
        {"id":1,"outputs":[{"type":"MASK"},{"type":"IMAGE"}]},
        {"id":2,"type":"ImageConcatMulti","inputs":[{"name":"image_1","type":"IMAGE,MASK"},{"name":"image_2","type":"IMAGE,MASK"}],"outputs":[{"type":"*"}]}],"links":[]});
    connect(&mut graph, (0, 0), (1, 0)).unwrap();
    connect(&mut graph, (0, 1), (1, 1)).unwrap();
    assert_eq!(graph["nodes"][1]["outputs"][0]["type"], "MASK");
    let id = graph["nodes"][1]["inputs"][0]["link"].clone();
    disconnect(&mut graph, &id);
    assert_eq!(graph["nodes"][1]["outputs"][0]["type"], "*");
    verify_links(&graph).unwrap();
}

/// 保留固定测试图的中途画面与原始结果，供原版独立重跑后比较 RGB。
/// 收包阶段不写截图，避免磁盘延迟改变 WebSocket 收包节奏。实际呈现另由窗口测量。
#[test]
#[ignore = "需要 18190 隔离推理服务，并显式指定 BETTER_CUI_INFERENCE_DEVICE"]
fn tiny_live_inference_roundtrip() -> Result<()> {
    use crate::{
        graph,
        probe::inference::{SERVER, begin},
    };
    let device = std::env::var("BETTER_CUI_INFERENCE_DEVICE")?;
    let mut app = begin(&device)?;
    let initial = app.doc.clone();
    let exposed = device == "cuda-subgraph";
    let sampler = if exposed { "7:3" } else { "3" };
    let result = if exposed { "7:5" } else { "5" };
    let expected_device = if exposed { "cuda" } else { device.as_str() };
    let mut cpu = crate::native::Cpu::new();
    let catalog = backend::catalog(SERVER)?;
    let api = crate::prompt::compile(&app.doc, &catalog)?;
    app.event(&cpu.ctx, Event::Catalog(catalog));
    let mut events = Vec::new();
    let done = backend::execute(SERVER, &app.doc, &api, |e| events.push(e))?;
    let mut frames = 0;
    let path = |stage| PathBuf::from(format!("target/tiny-{device}-{stage}.png"));
    for e in events {
        let preview = matches!(&e, Event::Live(id, _, true) if id == sampler);
        app.event(&cpu.ctx, e);
        if preview {
            frames += 1;
            if frames == 4 {
                cpu.snapshot(&mut app, Some(&path("live")))?;
            }
        }
    }
    app.event(&cpu.ctx, done);
    assert_eq!(frames, 8);
    cpu.snapshot(&mut app, Some(&path("final")))?;
    let data: V = serde_json::from_str(&app.gallery.text["6"])?;
    for key in ["unet_device", "decoder_device"] {
        assert_eq!(
            graph::text(&data[key]).split(':').next(),
            Some(expected_device)
        );
    }
    let original = app.gallery.nodes[result][0]
        .original
        .as_ref()
        .context("没有原图")?;
    assert_eq!(original.size, [256, 192]);
    original.save(&path("result"))?;
    assert_eq!(app.doc, initial, "显示实时帧时修改了工作流");
    if exposed {
        assert_eq!(app.geometry.as_ref().unwrap().exposed[&3], ["7:3", "7:5"]);
        save(
            &app.doc,
            &PathBuf::from("target/tiny-cuda-subgraph-workflow.json"),
        )?;
    }
    Ok(())
}

/// 对照 scripts/compat/states.py 的原版命令。只保存预置用例，状态比较覆盖子图内部。
#[test]
fn state_controls_bridge() -> Result<()> {
    // states.py 和 notes.py 按约定从源码树的 target/ 读取样例。
    // Cargo 的构建目录可能在别的磁盘，每个写出样例的用例都要能独立运行。
    std::fs::create_dir_all("target")?;
    for (name, keys) in [("gradient", "cbbmpcpm"), ("subgraph", "cpbm")] {
        let ctx = Context::default();
        let mut a = App::new(
            load(&PathBuf::from(format!("examples/{name}.json")))?,
            None,
            String::new(),
        );
        if name == "gradient" {
            a.doc["nodes"][0]["flags"]["pinned"] = json!(true);
            a.doc["nodes"][1]["mode"] = json!(4);
            a.canvas.selected = vec![0, 1];
        } else {
            a.canvas.selected = vec![1];
        }
        for _ in 0..3 {
            tick(&ctx, &mut a, vec![]);
        }
        let initial = a.doc.clone();
        for (index, k) in keys.chars().enumerate() {
            let (key, mods) = match k {
                'p' => (Key::P, Modifiers::NONE),
                'c' => (Key::C, Modifiers::ALT),
                'm' => (Key::M, Modifiers::COMMAND),
                _ => (Key::B, Modifiers::COMMAND),
            };
            find_shortcut(&ctx, &mut a, key, mods);
            assert_eq!(a.undo.len(), index + 1, "{name} step {index}");
            let file = PathBuf::from(format!("target/state-{name}-{index}.json"));
            save(&a.doc, &file)?;
            assert_eq!(load(&file)?, a.doc);
            if name == "gradient" && index == 1 {
                assert!(list(&a.doc["nodes"])[..2].iter().all(|n| n["mode"] == 4));
                assert_eq!(a.doc["nodes"][0]["flags"], json!({"pinned":true}));
            }
            if name == "subgraph" && index == 0 {
                assert!(
                    list(&subgraphs(&a.doc)[0]["nodes"])
                        .iter()
                        .all(|n| n["flags"]["collapsed"] == true)
                );
            }
        }
        for _ in 0..keys.len() {
            a.history(false);
        }
        assert_eq!(a.doc, initial);
    }
    Ok(())
}

/// scripts/compat/fold_layout.py 在原版上回放相同手势。边沿画出的端点
/// 只标记连线位置，展开后才从具体端口开始接线。
#[test]
fn fold_layout_mouse_and_history() {
    for (x, y, moves) in [
        (0., -15., true),
        (1., -15., true),
        (61., -30., true),
        (61., 0., false),
        (61., -1., true),
        (95., -15., true),
        (96., -15., false),
        (97., -15., false),
    ] {
        let (ctx, mut a) = setup();
        a.canvas.zoom = 1.;
        a.canvas.offset = vec2(200., 200.);
        a.doc["nodes"][0]["title"] = json!("背景色");
        a.canvas.selected = vec![0];
        let original = a.doc.clone();
        find_shortcut(&ctx, &mut a, Key::C, Modifiers::ALT);
        assert_eq!(a.doc["nodes"][0]["size"], original["nodes"][0]["size"]);
        let before = a.canvas.offset;
        let start = point(&a, x, y);
        let end = point(&a, 630., 174.);
        gesture(&ctx, &mut a, start, end);
        let delta = end - start;
        let shift = if moves { delta } else { vec2(0., 0.) };
        assert_eq!(
            pair(&a.doc["nodes"][0]["pos"]),
            [shift.x, shift.y],
            "{x},{y}"
        );
        assert_eq!(a.canvas.offset - before, delta - shift, "{x},{y}");
        assert_eq!(a.doc["links"], original["links"]);
        if moves {
            a.history(false);
        }
        a.history(false);
        assert_eq!(a.doc, original);
    }
    let (ctx, mut a) = setup();
    let start = point(&a, 221., 14.);
    let end = point(&a, 630., 174.);
    gesture(&ctx, &mut a, start, end);
    assert_eq!(a.doc["nodes"][4]["inputs"][1]["link"], 6);
}

#[test]
fn state_controls_pin_drag_and_history() {
    let (ctx, mut a) = setup();
    a.canvas.selected = vec![0];
    find_shortcut(&ctx, &mut a, Key::P, Modifiers::NONE);
    let pinned = a.doc.clone();
    assert_eq!(pinned["nodes"][0]["flags"]["pinned"], true);
    find_shortcut(&ctx, &mut a, Key::M, Modifiers::COMMAND);
    a.history(false);
    // 已固定节点的标题、调整手柄和折叠圆点不能改文档或破坏重做栈。
    for (x, y, drag) in [(75., -15., true), (226., 138., true), (15., -15., false)] {
        let start = point(&a, x, y);
        gesture(
            &ctx,
            &mut a,
            start,
            if drag { start + vec2(30., 12.) } else { start },
        );
        assert_eq!(a.doc, pinned);
        assert_eq!(a.redo.len(), 1);
    }
    find_shortcut(&ctx, &mut a, Key::C, Modifiers::ALT);
    assert_eq!(a.doc, pinned);
    assert_eq!(a.redo.len(), 1);
    a.history(true);
    assert_eq!(a.doc["nodes"][0]["mode"], 2);
    a.canvas.selected = vec![0, 1];
    let before = a.doc.clone();
    a.action(Action::Move(vec2(20., 30.))).unwrap();
    assert_eq!(a.doc["nodes"][0], before["nodes"][0]);
    assert_ne!(a.doc["nodes"][1]["pos"], before["nodes"][1]["pos"]);
    find_shortcut(&ctx, &mut a, Key::P, Modifiers::NONE);
    assert!(a.doc["nodes"][0]["flags"].get("pinned").is_none());
    assert_eq!(a.doc["nodes"][1]["flags"]["pinned"], true);
}

#[test]
fn state_controls_group_header() {
    let (ctx, mut a) = setup();
    a.canvas.selected = vec![0, 1];
    a.action(Action::GroupNew(Default::default())).unwrap();
    a.group_edit = None;
    let old = a.doc.clone();
    let header = point(&a, 50., -68.);
    gesture(&ctx, &mut a, header, header);
    assert!(a.canvas.group_selection().is_some());
    find_shortcut(&ctx, &mut a, Key::P, Modifiers::NONE);
    assert_eq!(a.doc["groups"][0]["flags"]["pinned"], true);
    assert_eq!(a.doc["nodes"], old["nodes"]);
    find_shortcut(&ctx, &mut a, Key::M, Modifiers::COMMAND);
    assert_eq!(a.doc["nodes"][0]["mode"], 2);
    assert_eq!(a.doc["nodes"][1]["mode"], 2);
    assert_eq!(a.doc["nodes"][2]["mode"], 0);
    let camera = a.camera();
    gesture(&ctx, &mut a, header, header + vec2(15., 30.));
    assert_eq!(camera, a.camera());
    assert_eq!(a.doc["groups"][0]["bounding"], old["groups"][0]["bounding"]);
    a.history(false);
    a.history(false);
    assert_eq!(a.doc, old);
}

/// 可选真实工作流只在内存切换选区，逐个校验旧标记、旁路和撤销。输出只含计数。
#[test]
fn state_controls_local_graphs() -> Result<()> {
    use crate::canvas::{StateChange, pinned};
    let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let (mut count, mut graphs, mut pins, mut bypass, mut collapsed) = (0, 0, 0, 0, 0);
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if !path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&path)?;
        let mut a = App::new(doc.clone(), None, String::new());
        for sub in std::iter::once(None).chain((0..subgraphs(&doc).len()).map(Some)) {
            a.navigate(sub);
            let nodes = list(&graph(&doc, sub)["nodes"]);
            graphs += 1;
            count += nodes.len();
            pins += nodes.iter().filter(|n| pinned(n)).count();
            bypass += nodes.iter().filter(|n| n["mode"] == 4).count();
            collapsed += nodes
                .iter()
                .filter(|n| n["flags"]["collapsed"] == true)
                .count();
            for op in [
                StateChange::Pin,
                StateChange::Collapse,
                StateChange::Mute,
                StateChange::Bypass,
            ] {
                a.canvas.selected = (0..nodes.len()).collect();
                a.change_state(op)?;
                for (n, old) in list(&a.g()["nodes"]).iter().zip(nodes) {
                    let ok = match op {
                        StateChange::Pin => pinned(n) != pinned(old),
                        StateChange::Collapse => {
                            (n["flags"]["collapsed"] != old["flags"]["collapsed"]) != pinned(old)
                        }
                        _ => n["mode"] == a.g()["nodes"][0]["mode"],
                    };
                    ensure!(ok, "选区状态变化异常");
                }
                if !a.undo.is_empty() {
                    a.history(false);
                }
                ensure!(doc == a.doc, "撤销不完整");
            }
        }
    }
    println!(
        "state_controls graphs={graphs} nodes={count} pinned={pins} bypass={bypass} collapsed={collapsed}"
    );
    Ok(())
}

/// 提交固定的配色示例，比较旁路前后的每个通道。第二个预览禁用时不应收到图片。
#[test]
#[ignore = "需要显式指定隔离测试后端"]
fn state_controls_pixels() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base.starts_with("http://127.0.0.1:"), "需要隔离服务");
    let path = PathBuf::from("examples/states.json");
    let mut a = App::new(load(&path)?, Some(path), base);
    let mut cpu = crate::native::Cpu::new();
    let image = |app: &App, id: &str| -> Result<image::RgbImage> {
        let file = &app.gallery.nodes[id][0].original.as_ref().unwrap().path;
        Ok(image::load_from_memory(&std::fs::read(file)?)?.to_rgb8())
    };
    // 此测试需要检查实际截图。事件测试的 tick 会丢弃纹理增量，
    // 因此必须让同一光栅器消费从首帧到后端返回结果的每一次更新。
    let run = |cpu: &mut crate::native::Cpu, app: &mut App| -> Result<()> {
        let until = std::time::Instant::now() + Duration::from_secs(45);
        app.start(true);
        while app.working() {
            ensure!(std::time::Instant::now() < until, "等待预览超时");
            cpu.snapshot(app, None)?;
            std::thread::sleep(Duration::from_millis(25));
        }
        ensure!(app.status.starts_with("完成"), "{}", app.status);
        Ok(())
    };
    run(&mut cpu, &mut a)?;
    assert!(!a.gallery.nodes.contains_key("9"));
    let first = image(&a, "6")?;
    assert_eq!(first.dimensions(), (768, 512));
    a.gallery.nodes["6"][0]
        .original
        .as_ref()
        .unwrap()
        .save(&PathBuf::from("target/state-result.png"))?;
    let capture = |cpu: &mut crate::native::Cpu, a: &mut App, stage: &str| -> Result<()> {
        let path = PathBuf::from(format!("target/state-{stage}.png"));
        cpu.snapshot(a, Some(&path))?;
        check_capture(&path);
        // 右上主预览的冷色渐变和反相后的暖色渐变必须出现在截图里。
        // 按像素范围统计，避免某个精确坐标在字体或 DPI 变化后落到边框上。
        let rgb = image::open(path)?.into_rgb8();
        let colors = rgb
            .enumerate_pixels()
            .filter(|(x, y, p)| {
                *x > 1050
                    && *y < 470
                    && if stage == "before" {
                        p[1] > 110 && p[2] > 120 && p[0] < 80
                    } else {
                        p[0] > 180 && p[2] < 160 && p[1] < 200
                    }
            })
            .count();
        ensure!(colors > 2000, "预览缺失 {stage} {colors}");
        Ok(())
    };
    capture(&mut cpu, &mut a, "before")?;
    use crate::canvas::StateChange;
    for (i, op) in [(6, StateChange::Bypass), (8, StateChange::Mute)] {
        a.canvas.selected = vec![i];
        a.change_state(op)?;
        assert_eq!(a.doc["nodes"][i]["mode"], 0);
    }
    a.canvas.selected.clear();
    save(&a.doc, &PathBuf::from("target/state-enabled.json"))?;
    run(&mut cpu, &mut a)?;
    let inverted = image(&a, "6")?;
    let mirror = image(&a, "9")?;
    assert_eq!(first.dimensions(), inverted.dimensions());
    assert_eq!(first.dimensions(), mirror.dimensions());
    // 首次下载量化到 8 位。服务器在浮点图上反相后再量化，允许一档舍入误差。
    let error = first
        .as_raw()
        .iter()
        .zip(inverted.as_raw())
        .map(|(&x, &y)| (255 - x).abs_diff(y))
        .max()
        .unwrap();
    assert!(error <= 1, "反相偏差 {error}");
    assert!(first != mirror && image::imageops::flip_horizontal(&first) == mirror);
    println!(
        "state_controls pixels={} invert_max_delta={error} horizontal_flip=match",
        first.width() * first.height()
    );
    capture(&mut cpu, &mut a, "after")?;
    Ok(())
}

/// 两个实例共享一份定义。批量折叠翻转两次，点击圆点和切换模式不触碰内部节点。
#[test]
fn state_controls_shared_and_bad_flags() -> Result<()> {
    use crate::canvas::StateChange;
    let mut doc = load(&PathBuf::from("examples/subgraph.json"))?;
    let fragment = crate::clipboard::copy(&doc, &[1])?;
    let (g, mut selected) = crate::clipboard::paste(&doc, None, &fragment.to_string(), None)?;
    doc = g;
    selected.push(1);
    let mut a = App::new(doc.clone(), None, String::new());
    a.canvas.selected = selected.clone();
    std::fs::create_dir_all("target")?;
    save(&doc, &PathBuf::from("target/state-shared-source.json"))?;
    a.change_state(StateChange::One(1))?;
    a.change_state(StateChange::Mute)?;
    assert_eq!(subgraphs(&a.doc), subgraphs(&doc));
    a.change_state(StateChange::Collapse)?;
    assert!(
        list(&subgraphs(&a.doc)[0]["nodes"])
            .iter()
            .all(|n| n["flags"]["collapsed"] == false)
    );
    save(&a.doc, &PathBuf::from("target/state-shared-result.json"))?;
    for _ in 0..3 {
        a.history(false);
    }
    assert_eq!(a.doc, doc);
    a.canvas.selected = selected;
    a.doc["nodes"][1]["flags"] = json!(["unknown"]);
    let prev = a.doc.clone();
    assert!(a.change_state(StateChange::Pin).is_err());
    assert_eq!(a.doc, prev);
    assert!(a.undo.is_empty());
    Ok(())
}

/// 新建、编辑、保存并撤销两个虚拟节点。文件仅包含内置渐变图和合成文本，供原版回读。
#[test]
fn notes_offline_creation_and_edit() -> Result<()> {
    let (ctx, mut a) = setup();
    let before = a.doc.clone();
    for (j, class) in crate::notes::TYPES.iter().enumerate() {
        let at = pos2(305. + 360. * j as f32, -300.);
        a.action(Action::AddNote(class, at))?;
        assert!(!a.working());
        a.canvas.fit = true;
        for _ in 0..3 {
            tick(&ctx, &mut a, vec![]);
        }
        let idx = 6 + j;
        let source = format!("# 画布说明 {j}\n\n**颜色** 与 `尺寸`\n\n- 校验预览\n- 保存工作流");
        inline_click(&ctx, &mut a, idx, 0);
        tick(&ctx, &mut a, vec![Input::Paste(source.clone())]);
        find_shortcut(&ctx, &mut a, Key::Escape, Modifiers::NONE);
        let n = &a.doc["nodes"][idx];
        assert_eq!(n["type"], *class);
        assert_eq!(n["widgets_values"][0], source);
        assert_eq!(n["widgets_values_named"]["text"], source);
        assert_eq!(pair(&n["pos"]), [at.x, at.y]);
        assert!(a.inline.is_none());
    }
    std::fs::create_dir_all("target")?;
    let path = PathBuf::from("target/notes-edit.json");
    save(&a.doc, &path)?;
    assert_eq!(load(&path)?, a.doc);
    for _ in 0..4 {
        a.history(false);
    }
    assert_eq!(a.doc, before);
    Ok(())
}

/// 链接与编辑共用正文区域，不能让点击链接进入编辑器或直接调起浏览器。
#[test]
fn notes_links_scroll_and_focus() {
    let ctx = Context::default();
    let source = format!(
        "[查看文档](https://example.org/guide)\n\n{}",
        "普通中文段落。\n\n".repeat(60)
    );
    let mut a = App::new(
        json!({"nodes":[{"id":1,"type":"MarkdownNote","pos":[0,0],"size":[420,250],"widgets_values":[source]}],"links":[]}),
        None,
        String::new(),
    );
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let area = a.canvas.fields[0].rect;
    let link = area.min + vec2(7., 10.);
    gesture(&ctx, &mut a, link, link);
    assert_eq!(
        a.canvas.note_link.as_deref(),
        Some("https://example.org/guide")
    );
    assert!(a.inline.is_none());
    find_shortcut(&ctx, &mut a, Key::Escape, Modifiers::NONE);
    assert!(a.canvas.note_link.is_none());
    let camera = a.camera();
    tick(&ctx, &mut a, vec![Input::PointerMoved(area.center())]);
    tick(
        &ctx,
        &mut a,
        vec![Input::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0., -4.),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        }],
    );
    for _ in 0..45 {
        tick(&ctx, &mut a, vec![]);
    }
    assert_eq!(a.camera(), camera);
    assert!(a.canvas.note_scroll["1"] > 10.);
    assert_eq!(a.doc, a.saved);
    assert!(a.undo.is_empty());
    inline_click(&ctx, &mut a, 0, 0);
}

/// 提交示例，确认 API 完全排除便签，实际返回单张指定颜色的图片。测试渲染器消费全部纹理增量。
#[test]
#[ignore = "仅用于专用测试后端"]
fn notes_backend_pixels() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base.starts_with("http://127.0.0.1:"), "需要隔离服务");
    let path = PathBuf::from("examples/notes.json");
    let doc = load(&path)?;
    let catalog = backend::catalog(&base)?;
    let api = prompt::compile(&doc, &catalog)?;
    assert_eq!(api.as_object().unwrap().len(), 2);
    assert_eq!(api["1"]["inputs"]["batch_size"], 1);
    assert_eq!(api["1"]["inputs"]["color"], 0x316594);
    let mut cpu = crate::native::Cpu::new();
    let mut a = App::new(doc.clone(), Some(path), base.clone());
    a.event(&cpu.ctx, Event::Catalog(catalog));
    let result = backend::execute(&base, &doc, &api, |e| a.event(&cpu.ctx, e))?;
    a.event(&cpu.ctx, result);
    let batch = &a.gallery.nodes["6"];
    assert_eq!(batch.len(), 1);
    let original = batch[0].original.as_ref().unwrap();
    original.save(&PathBuf::from("target/notes-result.png"))?;
    let rgb = image::load_from_memory(&std::fs::read(&original.path)?)?.to_rgb8();
    assert_eq!(rgb.dimensions(), (768, 512));
    assert!(rgb.pixels().all(|c| c.0 == [49, 101, 148]));
    let out = PathBuf::from("target/notes.png");
    cpu.snapshot(&mut a, Some(&out))?;
    check_capture(&out);
    assert_eq!(doc, a.doc);
    let displayed = image::open(out)?
        .to_rgb8()
        .pixels()
        .filter(|c| c.0 == [49, 101, 148])
        .count();
    ensure!(displayed > 20000, "画布缺少色样");
    println!("notes_api=2 output=1 exact_rgb=393216 displayed={displayed}");
    Ok(())
}

/// 原始便签从内存副本读入，逐张使用原始宽高排版。日志不记录原文、链接及文件路径。
#[test]
fn notes_local_read_only() -> Result<()> {
    let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let mut cpu = crate::native::Cpu::new();
    let (mut plain, mut markdown, mut chars, mut scrolled) = (0, 0, 0, 0);
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&path)?;
        for g in std::iter::once(&doc).chain(subgraphs(&doc)) {
            for n in list(&g["nodes"]) {
                match text(&n["type"]) {
                    "Note" => plain += 1,
                    "MarkdownNote" => markdown += 1,
                    _ => continue,
                }
                chars += text(&n["widgets_values"][0]).chars().count();
                let input = json!({"nodes":[n],"links":[]});
                let mut a = App::new(input.clone(), None, String::new());
                a.canvas.fit = false;
                a.canvas.zoom = 1.;
                let [x, y] = pair(&n["pos"]);
                a.canvas.offset = vec2(50. - x, 120. - y);
                cpu.snapshot(&mut a, None)?;
                ensure!(a.canvas.fields.len() == 1, "便签未绘制");
                let id = key(&n["id"]);
                a.canvas.note_scroll.insert(id.clone(), 1e6);
                cpu.snapshot(&mut a, None)?;
                scrolled += usize::from(a.canvas.note_scroll[&id] > 0.);
                ensure!(
                    a.doc == input && a.canvas.note_link.is_none(),
                    "阅读改变了文档或触发了链接"
                );
            }
        }
    }
    println!("notes_plain={plain} markdown={markdown} chars={chars} overflow={scrolled}");
    Ok(())
}

/// 自建目录刻意让错误类型和两个同类输入相邻。验证的是最终落到的槽位，
/// 不能只检查是否弹出搜索窗。
fn picker_catalog() -> V {
    json!({
        "Wrong":{"input":{"required":{"mask":["MASK"]}},"output":["MASK"]},
        "Pair":{"input":{"required":{"left":["IMAGE"],"mask":["MASK"],"right":["IMAGE"]}},"output":["MASK","IMAGE"]},
        "Any":{"input":{"required":{"x":["*"]}},"output":["*"]}
    })
}

fn picker_drop(ctx: &Context, a: &mut App, start: Pos2, end: Pos2, query: &str) {
    // Shift 在起拖时选择分支或移动输出，松开时另有独立的菜单含义。
    // 本组验证搜索，先建立拖动再松开修饰键。持续按住的路径由松线回放覆盖。
    let mods = ctx.input(|i| i.modifiers);
    if mods.shift {
        tick(
            ctx,
            a,
            vec![
                Input::PointerMoved(start),
                Input::PointerButton {
                    pos: start,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: mods,
                },
            ],
        );
        tick(ctx, a, vec![Input::PointerMoved(end)]);
        tick(
            ctx,
            a,
            vec![
                Input::ModifiersChanged(Modifiers::NONE),
                Input::PointerButton {
                    pos: end,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        tick(ctx, a, vec![]);
    } else {
        gesture(ctx, a, start, end);
    }
    assert!(a.search.is_some(), "未打开搜索 {}", a.status);
    // Pair 的多输入测试专门检查按端口选择，原版默认每个类只显示一项。
    if query.starts_with("Pair") {
        a.search.as_mut().unwrap().expand_ports();
    }
    tick(ctx, a, vec![Input::Text(query.into())]);
}

#[test]
fn picker_drag_keyboard_undo() {
    let (ctx, mut a) = setup();
    a.event(&ctx, Event::Catalog(picker_catalog()));
    let (src, end) = (point(&a, 222., 15.), point(&a, 420., 116.));
    picker_drop(&ctx, &mut a, src, end, "Pair");
    assert!(a.undo.is_empty());
    find_shortcut(&ctx, &mut a, Key::ArrowDown, Modifiers::NONE);
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    assert!(a.search.is_none());
    assert_eq!(a.canvas.selected, [6]);
    assert_eq!(a.doc["nodes"][6]["inputs"][2]["link"], 6);
    assert_eq!(a.doc["nodes"][6]["inputs"][2]["name"], "right");
    let node = &a.doc["nodes"][6];
    let [x, y] = pair(&node["pos"]);
    let center = pos2(x + pair(&node["size"])[0] * 0.5, y - 10.);
    assert!(center.distance(a.canvas.world(end)) < 0.01);
    assert_eq!(a.undo.len(), 1);
    verify_links(&a.doc).unwrap();
    let created = a.doc.clone();
    a.history(false);
    assert_eq!(a.doc, a.saved);
    a.history(true);
    assert_eq!(a.doc, created);
}

/// 临时放置不得截断原有的重做分支，也不能永久挤掉第 48 条历史。
#[test]
fn picker_cancel_keeps_history_branches() {
    for reused in [false, true] {
        let (ctx, mut app) = setup();
        app.event(&ctx, Event::Catalog(picker_catalog()));
        let (from, to) = (point(&app, 222., 15.), point(&app, 420., 116.));
        app.undo = (0..48).map(|i| json!({"revision":i})).collect();
        if reused {
            app.undo[47] = app.doc.clone();
        }
        app.redo = vec![json!({"revision":49})];
        let before = (app.doc.clone(), app.undo.clone(), app.redo.clone());
        picker_drop(&ctx, &mut app, from, to, "Any");
        find_shortcut(&ctx, &mut app, Key::Enter, Modifiers::NONE);
        assert!(app.placing_search());
        tick(&ctx, &mut app, vec![Input::PointerMoved(pos2(732., 540.))]);
        find_shortcut(&ctx, &mut app, Key::Escape, Modifiers::NONE);
        assert!(!app.placing_search());
        assert_eq!((app.doc, app.undo, app.redo), before);
    }
}

#[test]
fn picker_reverse_cancel_refresh_and_redo() {
    let (ctx, mut a) = setup();
    a.event(&ctx, Event::Catalog(picker_catalog()));
    a.action(Action::AddNote("Note", pos2(0., 0.))).unwrap();
    a.history(false);
    let (src, end) = (point(&a, 628., 155.), point(&a, 400., 114.));
    crate::canvas::release::set_reverse(&ctx, true);
    // 裸 Alt 会复制节点。启用扩展后，三键组合从已占用输入反向搜索，取消后仍须保留原连线和重做栈。
    let reverse = Modifiers::ALT | Modifiers::SHIFT | Modifiers::CTRL | Modifiers::COMMAND;
    tick(&ctx, &mut a, vec![Input::ModifiersChanged(reverse)]);
    picker_drop(&ctx, &mut a, src, end, "Wrong");
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    assert!(a.search.is_some());
    find_shortcut(&ctx, &mut a, Key::Escape, Modifiers::NONE);
    assert!(a.search.is_none());
    assert_eq!(a.saved, a.doc);
    assert_eq!(a.redo.len(), 1);
    tick(&ctx, &mut a, vec![Input::ModifiersChanged(reverse)]);
    picker_drop(&ctx, &mut a, src, end, "Pair");
    let mut next = picker_catalog();
    next["Pair"]["output"] = json!(["MASK", "MASK", "IMAGE"]);
    a.event(&ctx, Event::Catalog(next));
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    assert_eq!(a.doc["nodes"][6]["outputs"][2]["links"], json!([6]));
    assert_eq!(a.doc["nodes"][4]["inputs"][0]["link"], 6);
    assert!(list(&a.doc["nodes"][0]["outputs"][0]["links"]).is_empty());
    verify_links(&a.doc).unwrap();
    assert!(a.redo.is_empty());
    a.history(false);
    assert_eq!(a.doc, a.saved);
}

#[test]
fn picker_subgraph_and_branch() -> Result<()> {
    let (ctx, mut a) = setup();
    a.event(&ctx, Event::Catalog(picker_catalog()));
    let mid = point(&a, 425., 85.);
    tick(&ctx, &mut a, vec![Input::ModifiersChanged(Modifiers::ALT)]);
    gesture(&ctx, &mut a, mid, mid);
    tick(
        &ctx,
        &mut a,
        vec![Input::ModifiersChanged(Modifiers::SHIFT)],
    );
    let end = point(&a, 418., 122.);
    picker_drop(&ctx, &mut a, mid, end, "Pair left");
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    verify_links(a.g())?;
    assert_eq!(
        crate::routes::Routes::read(a.g())?.points[0]["linkIds"],
        json!([2, 6])
    );
    a.history(false);
    a.history(false);
    assert_eq!(a.doc, a.saved);
    a.canvas.selected = vec![3, 4];
    a.action(Action::Pack)?;
    a.action(Action::Open(4))?;
    tick(&ctx, &mut a, vec![]);
    let original = a.doc.clone();
    let [x, y] = pair(&a.g()["inputNode"]["bounding"]);
    let (src, end) = (point(&a, x + 160., y + 58.), point(&a, 565., 111.));
    picker_drop(&ctx, &mut a, src, end, "Pair left");
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    verify_links(a.g())?;
    assert_eq!(list(&a.g()["inputs"][1]["linkIds"]).len(), 2);
    assert!(list(&a.g()["links"]).last().unwrap().is_object());
    a.history(false);
    assert_eq!(a.doc, original);
    Ok(())
}

#[test]
fn picker_bad_slot_does_not_change_history() {
    let (_, mut a) = setup();
    a.action(Action::AddNote("Note", pos2(0., 0.))).unwrap();
    a.history(false);
    let node = prompt::create("Wrong", &picker_catalog()["Wrong"], [0., 0.]);
    let start = crate::canvas::LinkStart::Input((Some(4), 0));
    assert!(a.insert_from_search(node, Some((start, 0))).is_err());
    assert!(a.undo.is_empty() && a.redo.len() == 1 && a.doc == a.saved);
}

/// 仅运行内置图。在与原版对照的接线后追加预览，再从隔离服务读回每个像素。
#[test]
#[ignore = "需要隔离服务和真实节点目录"]
fn picker_backend_pixels() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base.starts_with("http://127.0.0.1:"), "需要隔离服务");
    let (ctx, mut a) = setup();
    a.base = base;
    let catalog = backend::catalog(&a.base)?;
    // 原版从已有连接的输入拖动会先拔线。对照从空输入出发，两端初始图一致。
    let (reverse_ctx, mut reverse) = setup();
    reverse.event(&reverse_ctx, Event::Catalog(catalog.clone()));
    reverse.action(Action::Detach(json!(2)))?;
    let (from, to) = (point(&reverse, 628., 155.), point(&reverse, 430., 125.));
    picker_drop(&reverse_ctx, &mut reverse, from, to, "ImageInvert");
    find_shortcut(&reverse_ctx, &mut reverse, Key::Enter, Modifiers::NONE);
    verify_links(reverse.g())?;
    assert_eq!(reverse.doc["nodes"][4]["inputs"][0]["link"], 6);
    save(&reverse.doc, &PathBuf::from("target/picker-reverse.json"))?;
    let mut capture = App::new(a.saved.clone(), None, String::new());
    capture.open_picker_probe(catalog.clone())?;
    let mut cpu = crate::native::Cpu::new();
    let screenshot = PathBuf::from("target/picker.png");
    cpu.snapshot(&mut capture, Some(&screenshot))?;
    check_capture(&screenshot);
    a.event(&ctx, Event::Catalog(catalog));
    let (src, end) = (point(&a, 222., 15.), point(&a, 430., 125.));
    picker_drop(&ctx, &mut a, src, end, "ImageInvert");
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    verify_links(a.g())?;
    assert_eq!(a.doc["nodes"][6]["type"], "ImageInvert");
    assert_eq!(a.doc["nodes"][6]["inputs"][0]["link"], 6);
    save(&a.doc, &PathBuf::from("target/picker-forward.json"))?;
    a.action(Action::Connect((Some(6), 0), (Some(5), 0)))?;
    save(&a.doc, &PathBuf::from("target/picker-run.json"))?;
    a.start(true);
    wait_for_preview(&ctx, &mut a);
    let path = &a.gallery.nodes["6"][0]
        .original
        .as_ref()
        .context("预览缺失")?
        .path;
    let rgb = image::load_from_memory(&std::fs::read(path)?)?.to_rgb8();
    assert_eq!(rgb.dimensions(), (768, 512));
    let color = a.doc["nodes"][0]["widgets_values"][3].as_u64().unwrap();
    let expected = [16, 8, 0].map(|shift| 255 - (color >> shift) as u8);
    let error = rgb
        .pixels()
        .flat_map(|p| p.0.into_iter().zip(expected).map(|(x, y)| x.abs_diff(y)))
        .max()
        .unwrap();
    println!(
        "picker_pixels={} invert_max_delta={error}",
        rgb.width() * rgb.height()
    );
    ensure!(error <= 1, "反相结果超出量化误差");
    Ok(())
}

/// 目录超过一百项时，方向键仍能选中虚拟列表末尾的节点。被模态框截获的
/// Ctrl+Enter 不能触发工作流提交。点击背景只关闭窗口，不穿透到底层节点。
#[test]
fn picker_full_catalog_and_background_cancel() -> Result<()> {
    let (ctx, mut a) = setup();
    let mut catalog = json!({});
    for i in 0..145 {
        catalog[format!("Item{i}")] = json!({"input":{},"output":[]});
    }
    a.event(&ctx, Event::Catalog(catalog));
    a.action(Action::Search(pos2(375., 106.)))?;
    tick(&ctx, &mut a, vec![]);
    tick(&ctx, &mut a, vec![]);
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::COMMAND);
    assert!(a.search.is_some() && a.serial == 0);
    let button = point(&a, 70., -15.);
    gesture(&ctx, &mut a, button, button);
    assert!(a.search.is_none() && a.canvas.selected.is_empty() && a.doc == a.saved);
    a.action(Action::Search(pos2(375., 106.)))?;
    tick(&ctx, &mut a, vec![]);
    tick(&ctx, &mut a, vec![]);
    find_shortcut(&ctx, &mut a, Key::ArrowUp, Modifiers::NONE);
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    assert_eq!(a.doc["nodes"][6]["type"], "Item144");
    Ok(())
}

/// 真实窗口一次轮询可以同时收齐空预编辑、提交文字和 Enter。确认候选词
/// 只能更新搜索结果。下一次独立的 Enter 才允许改变文档。
#[test]
fn picker_chinese_composition_and_no_match() -> Result<()> {
    use egui::ImeEvent;
    let (ctx, mut a) = setup();
    a.event(&ctx, Event::Catalog(picker_catalog()));
    a.action(Action::Search(pos2(400., 120.)))?;
    tick(&ctx, &mut a, vec![]);
    tick(&ctx, &mut a, vec![Input::Text("zzzzz".into())]);
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    assert!(a.search.is_some());
    find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
    let draft = |text: &str| {
        Input::Ime(ImeEvent::Preedit {
            text: text.into(),
            active_range_chars: None,
        })
    };
    tick(&ctx, &mut a, vec![draft("bianqian")]);
    tick(
        &ctx,
        &mut a,
        vec![
            draft(""),
            Input::Ime(ImeEvent::Commit("便签".into())),
            Input::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    assert!(a.search.is_some() && a.doc == a.saved);
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    assert_eq!(a.doc["nodes"][6]["type"], "Note");
    Ok(())
}

/// 与 scripts/compat/relink.py 共享一组手势。每个用例从同一渐变图出发，
/// 通过实际画布坐标拖放，再用一次撤销和重做检验整个修改边界。
fn relink_case(name: &str) -> Result<V> {
    let (ctx, mut a) = setup();
    let one = (222., 15.);
    let two = (222., 232.);
    let input = (628., 155.);
    let preview = (949., 155.);
    let body = (692., 126.);
    let second = (72., 203.);
    let (from, to, shift) = match name {
        "occupied" => (two, body, false),
        "free" => {
            a.action(Action::Detach(json!(3)))?;
            (one, body, false)
        }
        "input" => (input, preview, false),
        "to-out" => (input, two, false),
        "reverse" => {
            a.action(Action::Detach(json!(2)))?;
            (input, second, false)
        }
        "shift" => (one, two, true),
        "shiftbody" => (one, second, true),
        "fanout" => {
            a.action(Action::Connect((Some(0), 0), (Some(5), 0)))?;
            (one, two, true)
        }
        _ => unreachable!(),
    };
    tick(&ctx, &mut a, vec![]);
    let original = a.doc.clone();
    let depth = a.undo.len();
    if shift {
        tick(
            &ctx,
            &mut a,
            vec![Input::ModifiersChanged(Modifiers::SHIFT)],
        );
    }
    let (from, to) = (point(&a, from.0, from.1), point(&a, to.0, to.1));
    gesture(&ctx, &mut a, from, to);
    verify_links(a.g())?;
    let n = &a.doc["nodes"];
    assert!(a.search.is_none());
    match name {
        "occupied" => assert_eq!(n[4]["inputs"][0]["link"], 6),
        "free" => assert_eq!(n[4]["inputs"][1]["link"], 6),
        "input" => {
            assert!(n[4]["inputs"][0]["link"].is_null());
            assert_eq!(n[5]["inputs"][0]["link"], 6);
        }
        "to-out" => {
            assert_eq!(a.undo.len(), depth);
            assert_eq!(original, a.doc);
            return Ok(original);
        }
        "reverse" => assert_eq!(n[1]["outputs"][0]["links"], json!([3, 6])),
        "shift" | "shiftbody" => assert_eq!(n[1]["outputs"][0]["links"], json!([3, 6])),
        "fanout" => assert_eq!(n[1]["outputs"][0]["links"], json!([3, 7, 8])),
        _ => unreachable!(),
    }
    let result = a.doc.clone();
    assert_eq!(a.undo.len(), depth + 1);
    a.history(false);
    assert_eq!(a.doc, original);
    a.history(true);
    assert_eq!(a.doc, result);
    Ok(result)
}

const RELINK_CASES: [&str; 8] = [
    "occupied",
    "free",
    "input",
    "to-out",
    "reverse",
    "shift",
    "shiftbody",
    "fanout",
];

#[test]
fn relink_gestures_and_history() -> Result<()> {
    for name in RELINK_CASES {
        relink_case(name)?;
    }
    Ok(())
}

#[test]
fn relink_paths_shared_labels_and_rollback() -> Result<()> {
    use crate::{
        relink::LinkStart,
        routes::{Piece, Routes},
    };
    let (ctx, mut a) = setup();
    a.action(Action::Bend(Piece { edge: 1, end: None }, pos2(340., 125.)))?;
    a.action(Action::Branch(
        Piece {
            edge: 1,
            end: Some(1),
        },
        true,
        (Some(5), 0),
    ))?;
    a.doc["extra"]["linkExtensions"][0]["label"] = json!("保留样式");
    a.doc["extra"]["linkPresentation"] = json!({"2":{"color":"#123"},"6":{"label":"分支"}});
    let before = a.doc.clone();
    let depth = a.undo.len();
    let (start, bad, end) = (
        point(&a, 222., 15.),
        point(&a, 222., 449.),
        point(&a, 222., 232.),
    );
    tick(
        &ctx,
        &mut a,
        vec![Input::ModifiersChanged(Modifiers::SHIFT)],
    );
    gesture(&ctx, &mut a, start, bad);
    assert_eq!(a.undo.len(), depth);
    assert_eq!(a.doc, before);
    gesture(&ctx, &mut a, start, end);
    let moved = a.doc.clone();
    let mut expected = before["extra"].clone();
    expected["linkExtensions"][0]["id"] = json!(7);
    expected["linkExtensions"][1]["id"] = json!(8);
    expected["reroutes"][0]["linkIds"] = json!([7, 8]);
    expected["linkPresentation"] = json!({"7":{"color":"#123"},"8":{"label":"分支"}});
    assert_eq!(moved["extra"], expected);
    assert_eq!(moved["nodes"][1]["outputs"][0]["links"], json!([3, 7, 8]));
    assert_eq!(Routes::read(a.g())?.points[0]["linkIds"], json!([7, 8]));
    let old = LinkStart::MoveInput((Some(4), 0));
    a.action(Action::Relink(old, (Some(4), 1)))?;
    assert_eq!(a.g()["nodes"][4]["inputs"][1]["link"], 9);
    expected["linkExtensions"][0]["id"] = json!(9);
    expected["reroutes"][0]["linkIds"] = json!([9, 8]);
    expected["linkPresentation"] = json!({"9":{"color":"#123"},"8":{"label":"分支"}});
    assert_eq!(a.g()["extra"], expected);
    verify_links(a.g())?;
    a.history(false);
    assert_eq!(a.doc, moved);
    a.history(false);
    assert_eq!(a.doc, before);
    Ok(())
}

/// 同一输出上的两根悬空线，只有经过被迁移根点的支路需要改来源。
#[test]
fn relink_shared_tip_and_independent_tip() -> Result<()> {
    use crate::{
        relink::LinkStart,
        routes::{Piece, Routes},
    };
    let (_, mut a) = setup();
    a.action(Action::Bend(Piece { edge: 1, end: None }, pos2(319., 112.)))?;
    a.action(Action::Park(
        LinkStart::Branch(
            Piece {
                edge: 1,
                end: Some(1),
            },
            true,
        ),
        pos2(426., 61.),
    ))?;
    a.action(Action::Park(
        LinkStart::Output((Some(0), 0)),
        pos2(426., 241.),
    ))?;
    let before = a.doc.clone();
    a.action(Action::Relink(
        LinkStart::MoveOutput((Some(0), 0)),
        (Some(1), 0),
    ))?;
    let routes = Routes::read(a.g())?;
    assert_eq!(routes.floating.len(), 2);
    assert_eq!(routes.floating[0].path, [1, 2]);
    assert_eq!(routes.floating[0].link["origin_id"], 2);
    assert_eq!(routes.floating[0].link["id"], 6);
    assert_eq!(routes.floating[1].link, before["floatingLinks"][1]);
    assert_eq!(a.g()["nodes"][4]["inputs"][0]["link"], 8);
    verify_links(a.g())?;
    a.history(false);
    assert_eq!(a.doc, before);
    Ok(())
}

/// 端口分支顺序可以与边表不同。即使最后的计数器过期，也不能在换源
/// 时重用现有边号，或把名称、颜色和非标准尾部数据分配给另一条分支。
#[test]
fn relink_fanout_respects_port_order_and_preserves_metadata() -> Result<()> {
    use crate::relink::LinkStart;
    let (_, mut app) = setup();
    app.action(Action::Connect((Some(0), 0), (Some(5), 0)))?;
    app.doc["nodes"][0]["outputs"][0]["links"] = json!([6, 2]);
    app.doc["last_link_id"] = json!(1);
    app.doc["links"][1]
        .as_array_mut()
        .unwrap()
        .push(json!({"custom":"kept"}));
    app.doc["extra"]["linkPresentation"] =
        json!({"2":{"label":"A"},"6":{"hidden":true},"4":{"label":"mask"}});
    let before = app.doc.clone();
    let move_all = || Action::Relink(LinkStart::MoveOutput((Some(0), 0)), (Some(1), 0));
    app.action(move_all())?;
    assert_eq!(app.g()["nodes"][1]["outputs"][0]["links"], json!([3, 7, 8]));
    assert_eq!(app.g()["nodes"][5]["inputs"][0]["link"], 7);
    assert_eq!(app.g()["nodes"][4]["inputs"][0]["link"], 8);
    // 准备双支时替换了 PreviewImage 已占用的输入，旧 5 号边已经移除。
    assert_eq!(list(&app.g()["links"]).len(), 5);
    assert_eq!(app.g()["links"][3], json!([7, 2, 0, 6, 0, "IMAGE"]));
    assert_eq!(
        app.g()["links"][4],
        json!([8,2,0,5,0,"IMAGE",{"custom":"kept"}])
    );
    assert_eq!(
        app.g()["extra"]["linkPresentation"],
        json!({"7":{"hidden":true},"8":{"label":"A"},"4":{"label":"mask"}})
    );
    assert_eq!(app.g()["last_link_id"], 8);
    verify_links(app.g())?;
    app.history(false);
    assert_eq!(app.doc, before);
    // 对失去所属边的样式记录不猜测归属。冲突或编号溢出都应完整回滚。
    for counter in [1, u64::MAX - 1] {
        app.doc["last_link_id"] = json!(counter);
        app.doc["extra"]["linkPresentation"]["8"] = json!({"label":"orphan"});
        let original = app.doc.clone();
        let depth = app.undo.len();
        assert!(app.action(move_all()).is_err());
        assert_eq!(app.doc, original);
        assert_eq!(app.undo.len(), depth);
    }
    Ok(())
}

#[test]
fn relink_boundary_objects_and_atomic_failure() -> Result<()> {
    use crate::relink::LinkStart;
    let (_, mut a) = setup();
    a.canvas.selected = vec![3, 4];
    a.action(Action::Pack)?;
    a.action(Action::Open(4))?;
    let original = a.doc.clone();
    let shift = LinkStart::MoveOutput((None, 1));
    a.action(Action::Relink(shift, (None, 2)))?;
    verify_links(a.g())?;
    assert_eq!(list(&a.g()["inputs"][2]["linkIds"]).len(), 2);
    let dst = list(&a.g()["nodes"])
        .iter()
        .position(|n| n["type"] == "ImageCompositeMasked")
        .unwrap();
    let moved = a.doc.clone();
    let depth = a.undo.len();
    // 两个 IMAGE 分支都不能搬到 MASK 边界，失败不改变历史。
    assert!(
        a.action(Action::Relink(LinkStart::MoveOutput((None, 2)), (None, 0)))
            .is_err()
    );
    assert_eq!(a.doc, moved);
    assert_eq!(a.undo.len(), depth);
    a.action(Action::Relink(
        LinkStart::MoveInput((Some(dst), 0)),
        (None, 0),
    ))?;
    verify_links(a.g())?;
    assert!(a.g()["nodes"][dst]["inputs"][0]["link"].is_null());
    assert!(list(&a.g()["links"]).iter().all(V::is_object));
    a.history(false);
    a.history(false);
    assert_eq!(a.doc, original);
    Ok(())
}

#[test]
fn relink_picker_moves_existing_connections() -> Result<()> {
    let (ctx, mut a) = setup();
    a.event(&ctx, Event::Catalog(picker_catalog()));
    let original = a.doc.clone();
    let (start, end) = (point(&a, 628., 155.), point(&a, 425., 116.));
    picker_drop(&ctx, &mut a, start, end, "Pair right");
    find_shortcut(&ctx, &mut a, Key::Escape, Modifiers::NONE);
    // 原版移动输入到空白处后取消搜索会断开旧线，撤销必须精确恢复原图。
    assert!(a.doc["nodes"][4]["inputs"][0]["link"].is_null());
    assert_eq!(list(&a.doc["links"]).len(), 4);
    verify_links(a.g())?;
    assert_eq!(a.undo.len(), 1);
    a.history(false);
    assert_eq!(a.doc, original);
    picker_drop(&ctx, &mut a, start, end, "Pair right");
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    assert_eq!(a.doc["nodes"][6]["inputs"][2]["link"], 6);
    assert!(a.doc["nodes"][4]["inputs"][0]["link"].is_null());
    verify_links(a.g())?;
    a.history(false);
    assert_eq!(a.doc, original);
    let start = point(&a, 222., 15.);
    tick(
        &ctx,
        &mut a,
        vec![Input::ModifiersChanged(Modifiers::SHIFT)],
    );
    picker_drop(&ctx, &mut a, start, end, "Pair");
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    assert_eq!(a.doc["nodes"][6]["outputs"][1]["links"], json!([6]));
    verify_links(a.g())?;
    a.history(false);
    assert_eq!(a.doc, original);
    Ok(())
}

#[test]
#[ignore = "需要本地隔离测试服务"]
fn relink_browser_and_fanout_preview() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base.starts_with("http://127.0.0.1:"), "需要隔离服务");
    for name in RELINK_CASES {
        let doc = relink_case(name)?;
        save(&doc, &PathBuf::from(format!("target/relink-{name}.json")))?;
        if name != "fanout" {
            continue;
        }
        // 只运行从内置图生成的扇出示例。预览从第二个色块取图，遮罩合成的
        // 两个图像输入也指向它，检查像素可发现只移动了首条边的情况。
        let ctx = Context::default();
        let mut app = App::new(doc, None, base.clone());
        app.start(true);
        wait_for_preview(&ctx, &mut app);
        let path = &app.gallery.nodes["6"][0].original.as_ref().unwrap().path;
        let rgb = image::load_from_memory(&std::fs::read(path)?)?.to_rgb8();
        assert_eq!(rgb.dimensions(), (768, 512));
        let expected = [0x3b, 0xe4, 0xcb];
        let error = rgb
            .pixels()
            .flat_map(|p| p.0.into_iter().zip(expected).map(|(x, y)| x.abs_diff(y)))
            .max()
            .unwrap();
        println!(
            "relink_fanout_pixels={} max_channel_error={error}",
            rgb.width() * rgb.height()
        );
        ensure!(error <= 1, "移线后的预览不符");
    }
    Ok(())
}

#[test]
fn relink_priority_widget_and_mixed_targets() -> Result<()> {
    use crate::relink::LinkStart;
    let (ctx, mut a) = setup();
    // 放手点落在第二行参数而非圆点，不能误接第一个同类型控件。
    a.doc["nodes"][1]["outputs"][0]["type"] = json!("INT");
    let (from, to) = (point(&a, 222., 232.), point(&a, 90., 59.));
    gesture(&ctx, &mut a, from, to);
    assert_eq!(a.doc["nodes"][0]["inputs"][1]["link"], 6);
    a.history(false);
    // 同为未接线时优先具体类型。具体端口被占时，先选空的通配端口。
    a.doc["nodes"][1]["outputs"][0]["type"] = json!("IMAGE");
    a.doc["nodes"][4]["inputs"][0]["type"] = json!("*");
    a.action(Action::Detach(json!(2)))?;
    a.action(Action::Detach(json!(3)))?;
    let to = point(&a, 692., 126.);
    gesture(&ctx, &mut a, from, to);
    assert_eq!(a.doc["nodes"][4]["inputs"][1]["link"], 6);
    gesture(&ctx, &mut a, from, to);
    assert_eq!(a.doc["nodes"][4]["inputs"][0]["link"], 7);
    verify_links(a.g())?;
    // 旧端口为通配类型，同时带 MASK 和 IMAGE 两个分支。换成仅支持 IMAGE 的
    // 上游时，不能只搬走第一条。历史和两条连线的编号都要保持不变。
    a.doc["nodes"][1]["outputs"][0]["type"] = json!("*");
    a.action(Action::Connect((Some(1), 0), (Some(4), 2)))?;
    let before = a.doc.clone();
    let depth = a.undo.len();
    assert!(
        a.action(Action::Relink(
            LinkStart::MoveOutput((Some(1), 0)),
            (Some(0), 0)
        ))
        .is_err()
    );
    assert_eq!(a.doc, before);
    assert_eq!(a.undo.len(), depth);
    Ok(())
}

/// 同步 scripts/compat/floating.py 的两条路径。通过 Ctrl 松开创建和继续，
/// 按原版终端小圆环发起续接。手柄距圆心 16.65 个世界单位，随画布缩放。
fn floating_fixture() -> Result<(Context, App)> {
    let (ctx, mut a) = setup();
    // 这里专测快捷留线扩展，默认设置的 Ctrl 松手另有原版回放。
    crate::canvas::release::set_park(&ctx, true);
    a.action(Action::Detach(json!(3)))?;
    let before = a.doc.clone();
    let (src, first, second, input, third) = (
        point(&a, 222., 15.),
        point(&a, 315., 48.),
        point(&a, 440., 24.),
        point(&a, 628., 177.),
        point(&a, 425., 250.),
    );
    // 从普通端口提前按 Ctrl 会框选。逐帧模拟拉出连线后才按 Ctrl 留线，
    // 每次都松开 Ctrl，确保下一次手势的按下事件不继承上一次的修饰键。
    let park = |app: &mut App, start: Pos2, end: Pos2| {
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let button = |pos, pressed, modifiers| Input::PointerButton {
            pos,
            pressed,
            modifiers,
            button: PointerButton::Primary,
        };
        tick(
            &ctx,
            app,
            vec![
                Input::PointerMoved(start),
                button(start, true, Modifiers::NONE),
            ],
        );
        tick(&ctx, app, vec![Input::PointerMoved(end)]);
        tick(
            &ctx,
            app,
            vec![Input::ModifiersChanged(ctrl), button(end, false, ctrl)],
        );
        tick(&ctx, app, vec![Input::ModifiersChanged(Modifiers::NONE)]);
    };
    park(&mut a, src, first);
    assert_eq!(list(&a.doc["floatingLinks"]).len(), 1);
    let handle = 16.65 * a.canvas.zoom;
    park(&mut a, first + vec2(handle, 0.), second);
    park(&mut a, input, third);
    let paths = crate::routes::Routes::read(a.g())?;
    assert_eq!(paths.floating.len(), 2);
    assert_eq!(paths.floating[0].path, [1, 2]);
    assert_eq!(paths.floating[1].path, [3]);
    assert_eq!(a.doc["nodes"], before["nodes"]);
    assert_eq!(a.doc["links"], before["links"]);
    verify_links(a.g())?;
    Ok((ctx, a))
}

fn floating_connect(ctx: &Context, a: &mut App) -> Result<()> {
    let parked = a.doc.clone();
    let handle = 16.65 * a.canvas.zoom;
    let start = point(a, 440., 24.) + vec2(handle, 0.);
    let dest = point(a, 628., 155.);
    gesture(ctx, a, start, dest);
    assert_eq!(a.doc["nodes"][4]["inputs"][0]["link"], 8);
    assert_eq!(list(&a.doc["floatingLinks"]).len(), 1);
    let start = point(a, 425., 250.) - vec2(handle, 0.);
    let dest = point(a, 222., 232.);
    gesture(ctx, a, start, dest);
    assert!(list(&a.doc["floatingLinks"]).is_empty());
    assert_eq!(a.doc["nodes"][4]["inputs"][1]["link"], 9);
    verify_links(a.g())?;
    let r = crate::routes::Routes::read(a.g())?;
    assert_eq!(&r.paths[3..], &[vec![1, 2], vec![3]]);
    let result = a.doc.clone();
    a.history(false);
    a.history(false);
    assert_eq!(a.doc, parked);
    a.history(true);
    a.history(true);
    assert_eq!(a.doc, result);
    Ok(())
}

#[test]
fn floating_park_continue_undo() -> Result<()> {
    let (ctx, mut a) = floating_fixture()?;
    floating_connect(&ctx, &mut a)
}

#[test]
fn floating_pointer_move_reverse_delete_and_bend() -> Result<()> {
    let (ctx, mut a) = floating_fixture()?;
    let parked = a.doc.clone();
    let tip = point(&a, 440., 24.);
    gesture(&ctx, &mut a, tip, tip + vec2(17., 27.));
    let p = pair(&a.doc["extra"]["reroutes"][1]["pos"]);
    assert!((p[0] - 440.).abs() > 2.);
    a.history(false);
    tick(&ctx, &mut a, vec![]);
    let src = point(&a, 222., 232.);
    let dest = point(&a, 425., 250.);
    gesture(&ctx, &mut a, src, dest);
    assert_eq!(a.doc["nodes"][4]["inputs"][1]["link"], 8);
    a.history(false);
    let edge = list(&a.g()["links"]).len();
    a.action(Action::Bend(
        crate::routes::Piece { edge, end: Some(2) },
        pos2(372., 102.),
    ))?;
    assert_eq!(
        crate::routes::Routes::read(a.g())?.floating[0].path,
        [1, 4, 2]
    );
    a.action(Action::Delete)?;
    assert_eq!(crate::routes::Routes::read(a.g())?.floating[0].path, [1, 2]);
    a.canvas.points = [2].into();
    a.action(Action::Delete)?;
    assert_eq!(crate::routes::Routes::read(a.g())?.points.len(), 1);
    for _ in 0..3 {
        a.history(false);
    }
    assert_eq!(a.doc, parked);
    a.canvas.selected = vec![0, 4];
    a.action(Action::Delete)?;
    assert!(crate::routes::Routes::read(a.g())?.points.is_empty());
    verify_links(a.g())?;
    Ok(())
}

#[test]
fn floating_copy_pack_unpack_and_cycles() -> Result<()> {
    use crate::routes::Routes;
    let (_, mut a) = floating_fixture()?;
    let data = crate::clipboard::copy(a.g(), &[0])?;
    let (pasted, ids) = crate::clipboard::paste(&a.doc, None, &data.to_string(), None)?;
    let routes = Routes::read(&pasted)?;
    assert_eq!(routes.floating.len(), 3);
    assert_eq!(routes.floating[2].owner(), &pasted["nodes"][ids[0]]["id"]);
    assert_eq!(routes.floating[2].path, [4, 5]);
    a.canvas.selected = vec![0];
    a.action(Action::Pack)?;
    assert_eq!(Routes::read(a.g())?.floating.len(), 1);
    assert_eq!(Routes::read(&subgraphs(&a.doc)[0])?.floating.len(), 1);
    a.action(Action::Unpack)?;
    let expanded = Routes::read(a.g())?;
    assert_eq!(expanded.floating.len(), 2);
    assert_eq!(expanded.points.len(), 3);
    let mut bad = a.doc.clone();
    let id = bad["floatingLinks"][0]["parentId"].clone();
    bad["extra"]["reroutes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|p| p["id"] == id)
        .unwrap()["parentId"] = id.clone();
    assert!(Routes::read(&bad).is_err());
    Ok(())
}

#[test]
fn floating_search_and_shared_prefix() -> Result<()> {
    use crate::{
        relink::LinkStart,
        routes::{Piece, Routes},
    };
    let (ctx, mut a) = setup();
    a.action(Action::Bend(Piece { edge: 1, end: None }, pos2(319., 112.)))?;
    a.action(Action::Park(
        LinkStart::Branch(
            Piece {
                edge: 1,
                end: Some(1),
            },
            true,
        ),
        pos2(426., 61.),
    ))?;
    a.action(Action::Detach(json!(2)))?;
    assert_eq!(Routes::read(a.g())?.floating[0].path, [1, 2]);
    a.event(&ctx, Event::Catalog(picker_catalog()));
    tick(&ctx, &mut a, vec![]);
    let (start, end) = (point(&a, 426., 61.), point(&a, 512., 200.));
    tick(
        &ctx,
        &mut a,
        vec![Input::ModifiersChanged(Modifiers::SHIFT)],
    );
    picker_drop(&ctx, &mut a, start, end, "Pair left");
    find_shortcut(&ctx, &mut a, Key::Enter, Modifiers::NONE);
    assert_eq!(a.doc["nodes"][6]["inputs"][0]["link"], 7);
    assert!(list(&a.g()["floatingLinks"]).is_empty());
    assert_eq!(Routes::read(a.g())?.paths.last().unwrap(), &vec![1, 2]);
    verify_links(a.g())?;
    Ok(())
}

#[test]
#[ignore = "需要隔离的本机后端"]
fn floating_browser_and_preview() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base.starts_with("http://127.0.0.1:"), "需要隔离服务");
    let (ctx, mut a) = floating_fixture()?;
    save(&a.doc, &PathBuf::from("target/floating-pending.json"))?;
    save(
        &floating_joined(false)?,
        &PathBuf::from("target/floating-joined.json"),
    )?;
    let mut parked = App::new(a.doc.clone(), None, String::new());
    let mut cpu = crate::native::Cpu::new();
    cpu.snapshot(&mut parked, Some(&PathBuf::from("target/floating.png")))?;
    floating_connect(&ctx, &mut a)?;
    save(&a.doc, &PathBuf::from("target/floating-connected.json"))?;
    let catalog = backend::catalog(&base)?;
    assert_eq!(
        prompt::compile(&a.saved, &catalog)?,
        prompt::compile(&a.doc, &catalog)?
    );
    a.base = base;
    let image = |app: &App| -> Result<image::RgbImage> {
        let path = &app.gallery.nodes["6"][0].original.as_ref().unwrap().path;
        Ok(image::load_from_memory(&std::fs::read(path)?)?.to_rgb8())
    };
    a.start(true);
    wait_for_preview(&ctx, &mut a);
    let after = image(&a)?;
    let mut reference = App::new(a.saved.clone(), None, a.base.clone());
    let ctx = Context::default();
    reference.start(true);
    wait_for_preview(&ctx, &mut reference);
    assert!(image(&reference)? == after);
    // 展开带外部线头的实例，交给原版重开，再在隔离后端验证接回后的像素。
    let packed = instance_with_wire_ends()?;
    save(&packed.doc, &PathBuf::from("target/floating-instance.json"))?;
    let mut expanded = expanded_wire_ends()?;
    save(
        &expanded.doc,
        &PathBuf::from("target/floating-expanded.json"),
    )?;
    reconnect_expanded(&mut expanded)?;
    save(
        &expanded.doc,
        &PathBuf::from("target/floating-reconnected.json"),
    )?;
    expanded.base = reference.base.clone();
    expanded.start(true);
    wait_for_preview(&ctx, &mut expanded);
    assert!(image(&expanded)? == after);
    let mut fanout = fanout_instance()?;
    save(
        &fanout.doc,
        &PathBuf::from("target/floating-fanout-instance.json"),
    )?;
    fanout.action(Action::Unpack)?;
    save(
        &fanout.doc,
        &PathBuf::from("target/floating-fanout-expanded.json"),
    )?;
    reconnect_fanout(&mut fanout)?;
    save(
        &fanout.doc,
        &PathBuf::from("target/floating-fanout-reconnected.json"),
    )?;
    fanout.base = reference.base.clone();
    fanout.start(true);
    wait_for_preview(&ctx, &mut fanout);
    assert!(image(&fanout)? == after);
    println!(
        "floating_fanout_pixels={} exact=match",
        after.width() * after.height()
    );
    println!(
        "floating_expand_pixels={} exact=match",
        after.width() * after.height()
    );
    println!(
        "floating_pixels={} exact=match",
        after.width() * after.height()
    );
    Ok(())
}

/// 两种拖动方向都必须得到同一个输出到输入的路径。悬空线自己的编号退出使用，
/// 生成的普通边要在原有最高编号之后，并能一次撤销为两条独立悬空线。
fn floating_joined(reverse: bool) -> Result<V> {
    let (ctx, mut a) = floating_fixture()?;
    let before = a.doc.clone();
    let h = 16.65 * a.canvas.zoom;
    let top = point(&a, 440., 24.);
    let bottom = point(&a, 425., 250.);
    let (from, to) = if reverse {
        (bottom - vec2(h, 0.), top)
    } else {
        (top + vec2(h, 0.), bottom)
    };
    gesture(&ctx, &mut a, from, to);
    let r = crate::routes::Routes::read(a.g())?;
    assert!(r.floating.is_empty());
    assert_eq!(r.paths.last(), Some(&vec![1, 2, 3]));
    assert_eq!(a.doc["nodes"][4]["inputs"][1]["link"], 8);
    verify_links(a.g())?;
    let after = a.doc.clone();
    a.history(false);
    assert_eq!(a.doc, before);
    Ok(after)
}

#[test]
fn floating_join_both_directions() -> Result<()> {
    assert_eq!(floating_joined(false)?, floating_joined(true)?);
    Ok(())
}

#[test]
fn floating_instance_slot_move_and_protected_remove() -> Result<()> {
    use crate::{
        relink::LinkStart,
        subgraph::ports::{Change, edit},
    };
    let (_, mut a) = setup();
    a.canvas.selected = vec![3, 4];
    a.action(Action::Pack)?;
    let id = a.doc["nodes"][4]["inputs"][1]["link"].clone();
    a.action(Action::Detach(id))?;
    a.action(Action::Park(
        LinkStart::Input((Some(4), 1)),
        pos2(330., 72.),
    ))?;
    let moved = edit(&a.doc, 0, true, 1, &Change::Move(2))?;
    assert_eq!(moved["floatingLinks"][0]["target_slot"], 2);
    assert!(edit(&moved, 0, true, 2, &Change::Remove).is_err());
    crate::routes::Routes::read(&moved)?;
    Ok(())
}

/// 两个内部输入分线点使反向顺序可观测。输出端同时连着预览和一条悬空线，
/// 展开后必须继续共享原来的前缀。只用内置的无模型渐变图。
fn instance_with_wire_ends() -> Result<App> {
    use crate::{relink::LinkStart, routes::Piece};
    let mut a = routed_gradient();
    a.action(Action::Bend(Piece { edge: 1, end: None }, pos2(537., 120.)))?;
    a.canvas.selected = vec![3, 4];
    a.canvas.points = [3, 4, 5, 7].into();
    a.action(Action::Pack)?;
    let edge = a.doc["nodes"][4]["inputs"][1]["link"].clone();
    a.action(Action::Detach(edge))?;
    a.action(Action::Park(
        LinkStart::Input((Some(4), 1)),
        pos2(368., 76.),
    ))?;
    a.action(Action::Park(
        LinkStart::Output((Some(4), 0)),
        pos2(928., 48.),
    ))?;
    a.canvas.selected = vec![4];
    a.canvas.points.clear();
    Ok(a)
}

fn expanded_wire_ends() -> Result<App> {
    use crate::routes::Routes;
    let mut a = instance_with_wire_ends()?;
    let before = a.doc.clone();
    let ctx = Context::default();
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    find_shortcut(&ctx, &mut a, Key::G, Modifiers::COMMAND | Modifiers::ALT);
    assert!(subgraphs(&a.doc).is_empty(), "{}", a.status);
    let r = Routes::read(a.g())?;
    assert_eq!(r.floating.len(), 2);
    verify_links(a.g())?;
    let composite = &a.doc["nodes"][5];
    assert_eq!(composite["type"], "ImageCompositeMasked");
    for (i, f) in r.floating.iter().enumerate() {
        let prior = &before["floatingLinks"][i];
        assert_eq!(f.link["id"], prior["id"]);
        assert_eq!(f.link["parentId"], prior["parentId"]);
        assert_eq!(f.owner(), &composite["id"]);
        assert_eq!(
            f.link[if f.out() {
                "origin_slot"
            } else {
                "target_slot"
            }],
            0
        );
        let positions: Vec<_> = f
            .path
            .iter()
            .map(|id| pair(&r.points.iter().find(|p| p["id"] == *id).unwrap()["pos"]))
            .collect();
        if f.out() {
            assert_eq!(positions, [[840., 80.], [928., 48.]]);
            assert!(r.paths.iter().any(|p| p.first() == f.path.first()));
        } else {
            assert_eq!(positions, [[537., 120.], [525., 100.], [368., 76.]]);
        }
    }
    let after = a.doc.clone();
    a.history(false);
    assert_eq!(a.doc, before);
    a.history(true);
    assert_eq!(a.doc, after);
    Ok(a)
}

#[test]
fn floating_expand_both_ends_and_reconnect() -> Result<()> {
    let mut a = expanded_wire_ends()?;
    reconnect_expanded(&mut a)
}

/// 测试续接走和画布相同的路径重建函数。输出接回同一预览口，不能误删共享前缀。
fn reconnect_expanded(a: &mut App) -> Result<()> {
    use crate::routes::{Routes, floating};
    for f in Routes::read(a.g())?.floating {
        let end = if f.out() { (Some(3), 0) } else { (Some(0), 0) };
        floating::finish(&mut a.doc, f.link["id"].as_u64().unwrap(), end, None)?;
    }
    let routes = Routes::read(a.g())?;
    assert!(routes.floating.is_empty());
    assert!(route_positions(a.g()).contains(&vec![[368., 76.], [525., 100.], [537., 120.]]));
    assert!(route_positions(a.g()).contains(&vec![[840., 80.], [928., 48.]]));
    verify_links(a.g())
}

/// 同一边界输入驱动合成器的两个插槽。内部路径共享一个拐点，外部线头也
/// 带有中间点。分裂后接回不同的图像源，能够检出路径顺序和固定端串线。
fn fanout_instance() -> Result<App> {
    use crate::{relink::LinkStart, routes::Routes};
    let (_, mut a) = setup();
    wire(&mut a.doc, (Some(0), 0), (Some(4), 1))?;
    a.canvas.selected = vec![3, 4];
    a.action(Action::Pack)?;
    let inputs = list(&a.doc["nodes"][4]["inputs"]);
    let slot = inputs.iter().position(|p| p["type"] == "IMAGE").unwrap();
    a.action(Action::Detach(inputs[slot]["link"].clone()))?;
    let child = graph_mut(&mut a.doc, Some(0));
    let ids = child["inputs"][slot]["linkIds"].clone();
    assert_eq!(list(&ids).len(), 2);
    for l in child["links"].as_array_mut().unwrap() {
        if list(&ids).contains(&l["id"]) {
            l["parentId"] = json!(41 + port(l, 4)?);
        }
    }
    child["reroutes"] = json!([
        {"id":40,"pos":[478.,98.],"linkIds":ids},
        {"id":41,"pos":[524.,90.],"linkIds":[ids[0]],"parentId":40},
        {"id":42,"pos":[524.,144.],"linkIds":[ids[1]],"parentId":40}
    ]);
    Routes::read(child)?;
    a.action(Action::Park(
        LinkStart::Input((Some(4), slot)),
        pos2(414., 96.),
    ))?;
    let start = Routes::read(a.g())?.floating[0].start(a.g())?;
    a.action(Action::Park(start, pos2(363., 77.)))?;
    a.canvas.selected = vec![4];
    a.canvas.points.clear();
    Ok(a)
}

fn reconnect_fanout(a: &mut App) -> Result<()> {
    use crate::routes::{Routes, floating};
    for f in Routes::read(a.g())?.floating {
        let source = port(&f.link, 4)?;
        floating::finish(
            &mut a.doc,
            f.link["id"].as_u64().unwrap(),
            (Some(source), 0),
            None,
        )?;
    }
    assert!(Routes::read(a.g())?.floating.is_empty());
    assert!(route_positions(a.g()).contains(&vec![
        [363., 77.],
        [414., 96.],
        [478., 98.],
        [524., 90.]
    ]));
    assert!(route_positions(a.g()).contains(&vec![
        [363., 109.],
        [414., 96.],
        [478., 98.],
        [524., 144.]
    ]));
    verify_links(a.g())
}

#[test]
fn floating_expand_fanout_is_atomic() -> Result<()> {
    use crate::routes::Routes;
    let mut a = fanout_instance()?;
    a.doc["floatingLinks"][0]["custom"] = json!("external");
    a.doc["extra"]["reroutes"][0]["custom"] = json!("bend");
    let before = a.doc.clone();
    let mut incompatible = before.clone();
    graph_mut(&mut incompatible, Some(0))["nodes"][1]["inputs"][1]["type"] = json!("MASK");
    a.doc = incompatible.clone();
    let message = a.action(Action::Unpack).unwrap_err().to_string();
    assert!(message.contains("类型"), "{message}");
    assert_eq!(a.doc, incompatible);
    a.doc = before.clone();
    a.action(Action::Unpack)?;
    let routes = Routes::read(a.g())?;
    assert_eq!(routes.floating.len(), 2);
    assert_eq!(routes.points.len(), 8);
    assert_eq!(
        routes
            .points
            .iter()
            .filter(|p| p["custom"] == "bend")
            .count(),
        2
    );
    let [first, second] = routes.floating.as_slice() else {
        unreachable!()
    };
    assert_eq!(first.link["id"], before["floatingLinks"][0]["id"]);
    assert_eq!(
        first.link["parentId"],
        before["floatingLinks"][0]["parentId"]
    );
    assert_ne!(first.link["id"], second.link["id"]);
    assert_eq!(second.link["custom"], "external");
    assert!(first.path.iter().all(|id| !second.path.contains(id)));
    let after = a.doc.clone();
    a.history(false);
    assert_eq!(a.doc, before);
    a.history(true);
    assert_eq!(a.doc, after);
    reconnect_fanout(&mut a)
}

/// 使用与窗口一致的键盘和拖动事件续接两个相邻的小圆环。和直接调用
/// finish 的结果对照，防止连到另一分支或拖走了分线点。
#[test]
fn floating_expand_fanout_drag() -> Result<()> {
    let mut a = App::fanout_example()?;
    let ctx = Context::default();
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    a.canvas.selected = vec![4];
    find_shortcut(&ctx, &mut a, Key::G, Modifiers::COMMAND | Modifiers::ALT);
    let expanded = a.doc.clone();
    let mut reference = App::new(expanded.clone(), None, String::new());
    reconnect_fanout(&mut reference)?;
    let handle = 16.65 * a.canvas.zoom;
    for (y, dest_y) in [(77., 15.), (109., 232.)] {
        let start = point(&a, 363., y) - vec2(handle, 0.);
        let dest = point(&a, 222., dest_y);
        gesture(&ctx, &mut a, start, dest);
    }
    assert_eq!(a.doc["links"], reference.doc["links"]);
    assert_eq!(route_positions(&a.doc), route_positions(&reference.doc));
    a.history(false);
    a.history(false);
    assert_eq!(a.doc, expanded);
    Ok(())
}

/// 一拖三，包含第二个节点和已有线头占位。使用陈旧计数器模拟旧版文档，
/// 验证分支编号和初始命中位置不会覆盖其他端点。
#[test]
fn floating_expand_fanout_three_targets() -> Result<()> {
    use crate::{relink::LinkStart, routes::Routes};
    let (_, mut a) = setup();
    let mut extra = a.doc["nodes"][5].clone();
    extra["inputs"][0]["link"] = V::Null;
    let extra = insert(&mut a.doc, extra)?;
    for end in [(Some(4), 1), (Some(extra), 0)] {
        wire(&mut a.doc, (Some(0), 0), end)?;
    }
    a.canvas.selected = vec![3, 4, extra];
    a.action(Action::Pack)?;
    let inputs = list(&a.doc["nodes"][4]["inputs"]);
    let slot = inputs.iter().position(|p| p["type"] == "IMAGE").unwrap();
    a.action(Action::Detach(inputs[slot]["link"].clone()))?;
    a.action(Action::Park(
        LinkStart::Input((Some(4), slot)),
        pos2(363., 77.),
    ))?;
    a.action(Action::Park(
        LinkStart::Output((Some(0), 0)),
        pos2(363., 109.),
    ))?;
    a.doc["last_link_id"] = json!(0);
    graph_mut(&mut a.doc, Some(0))["state"]["lastRerouteId"] = json!(600);
    a.canvas.selected = vec![4];
    a.canvas.points.clear();
    a.action(Action::Unpack)?;
    let r = Routes::read(a.g())?;
    assert_eq!(r.floating.len(), 4);
    assert_eq!(r.points.len(), 4);
    assert_eq!(
        r.points
            .iter()
            .filter(|p| p["id"].as_u64().unwrap() > 600)
            .count(),
        2
    );
    let mut ys: Vec<_> = r.points.iter().map(|p| pair(&p["pos"])[1] as i32).collect();
    ys.sort();
    assert_eq!(ys, [77, 109, 141, 173]);
    verify_links(a.g())
}

/// 实例的一条输出分出两条悬空线。移动实例后，只应移动内部前缀；
/// 逐个接回仍需共享同一个前缀点，不能把线头误合并成一个。
#[test]
fn floating_expand_shared_outlet_and_missing_inlet() -> Result<()> {
    use crate::{
        relink::LinkStart,
        routes::Routes,
        subgraph::ports::{Change, edit},
    };
    let mut a = instance_with_wire_ends()?;
    a.action(Action::Park(
        LinkStart::Output((Some(4), 0)),
        pos2(956., 308.),
    ))?;
    a.canvas.selected = vec![4];
    a.canvas.points.clear();
    a.action(Action::Move(vec2(43., -24.)))?;
    let dangling = edit(&a.doc, 0, true, 1, &Change::Disconnect)?;
    let copy = dangling.clone();
    assert!(crate::subgraph::unpack(&dangling, None, &[4], &V::Null).is_err());
    assert_eq!(copy, dangling);
    a.action(Action::Unpack)?;
    let routes = Routes::read(a.g())?;
    let wires: Vec<_> = routes.floating.iter().filter(|f| f.out()).collect();
    assert_eq!(wires.len(), 2);
    assert_eq!(wires[0].path[0], wires[1].path[0]);
    let pos = |id: u64| pair(&routes.points.iter().find(|p| p["id"] == id).unwrap()["pos"]);
    assert_eq!(pos(wires[0].path[0]), [883., 56.]);
    assert_eq!(pos(wires[0].path[1]), [928., 48.]);
    assert_eq!(pos(wires[1].path[1]), [956., 308.]);
    verify_links(a.g())
}

/// 原版会从实例的 inputs 隐去未接线的控件。模拟定义中额外的前置控件，
/// 实例仍只有 mask、destination、source。按位置映射会把线接错或产生空端口。
#[test]
fn floating_expand_compressed_instance_inputs() -> Result<()> {
    let mut doc = parse(include_str!("../examples/floating-instance.json"))?;
    let child = graph_mut(&mut doc, Some(0));
    let boundary = child["inputNode"]["id"].clone();
    for edge in child["links"].as_array_mut().unwrap() {
        if slot(edge, 1) == &boundary {
            let next = port(edge, 2)? + 1;
            set_slot(edge, 2, json!(next));
        }
    }
    child["inputs"].as_array_mut().unwrap().insert(
        0,
        json!({"name":"unused","type":"INT","widget":{"name":"unused"},"linkIds":[]}),
    );
    verify_links(child)?;
    let (flat, inserted) = crate::subgraph::unpack(&doc, None, &[4], &V::Null)?;
    let f = &flat["floatingLinks"][0];
    let dest = &flat["nodes"][inserted[1]];
    assert_eq!(f["target_id"], dest["id"]);
    assert_eq!(dest["inputs"][port(f, 4)?]["name"], "destination");
    verify_links(&flat)?;
    let mut a = App::new(flat, None, String::new());
    reconnect_expanded(&mut a)
}

/// 固定起始策略，验证按钮改变模式、保留占位与扩展数据，不依赖随机值恰好不同。
#[test]
fn controls_seed_offline_pointer_history() -> Result<()> {
    let ctx = Context::default();
    let mut doc = parse(include_str!("../examples/controls.json"))?;
    let n = &mut doc["nodes"][3];
    n["widgets_values"][1] = json!("increment");
    n["widgets_values_named"]["control_after_generate"] = json!("increment");
    let mut app = App::new(doc.clone(), None, String::new());
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    let pos = point(&app, 100., 265. + 82.);
    gesture(&ctx, &mut app, pos, pos);
    let after = app.doc.clone();
    let seed = &after["nodes"][3];
    assert_eq!(seed["widgets_values"][1], "fixed");
    assert_eq!(
        seed["widgets_values_named"]["seed"],
        seed["widgets_values"][0]
    );
    assert!(seed["widgets_values"][0].as_u64().unwrap() < 1 << 50);
    assert_eq!(list(&seed["widgets_values"]).len(), 3);
    assert!(seed["widgets_values"][2].is_null());
    assert!(!app.working() && app.serial == 0);
    app.history(false);
    assert_eq!(app.doc, doc);
    app.history(true);
    assert_eq!(app.doc, after);
    app.catalog = json!({"easy seed":{}});
    app.busy = true;
    assert!(app.action(Action::ManualSeed(3, true)).is_err());
    assert_eq!(app.doc, after);
    let mut linked = seed.clone();
    linked["inputs"] = json!([{"name":"seed","link":7}]);
    assert!(crate::controls::randomize(&linked).is_err());
    Ok(())
}

#[test]
fn controls_rtx_resize_history_and_links() -> Result<()> {
    let mut doc = parse(include_str!("../examples/controls.json"))?;
    let n = &mut doc["nodes"][1];
    n["widgets_values_named"]["custom"] = json!(true);
    n["inputs"].as_array_mut().unwrap().extend([
        json!({"name":"resize_type.scale","type":"FLOAT","link":null,"widget":{"name":"resize_type.scale"}}),
        json!({"name":"quality","type":"COMBO","link":4,"widget":{"name":"quality"}}),
        json!({"name":"resize_type","link":null,"widget":{"name":"resize_type"}})]);
    let old = prompt::names(n, crate::controls::editor_meta(n, &V::Null));
    let mut change = n.clone();
    change["widgets_values"][0] = json!("target dimensions");
    // 保留的普通连接与独立悬空线都会前移一格，边号与路径必须保留。
    doc["nodes"].as_array_mut().unwrap().push(
        json!({"id":6,"type":"PrimitiveNode","inputs":[],"outputs":[{"type":"COMBO","links":[4]}]}),
    );
    doc["links"]
        .as_array_mut()
        .unwrap()
        .push(json!([4, 6, 0, 2, 2, "COMBO"]));
    doc["floatingLinks"] = json!([{"id":5,"target_id":2,"target_slot":3,"parentId":7}]);
    let mut app = App::new(doc.clone(), None, String::new());
    app.apply_widgets(1, change.clone(), &old)?;
    let changed = &app.doc["nodes"][1];
    let new = crate::controls::editor_meta(changed, &V::Null);
    assert_eq!(
        changed["widgets_values"],
        json!(["target dimensions", 1920, 1080, "ULTRA"])
    );
    assert_eq!(
        changed["widgets_values_named"],
        json!({"resize_type":"target dimensions","resize_type.width":1920,"resize_type.height":1080,"quality":"ULTRA","custom":true})
    );
    assert!(crate::controls::min_height(changed, new) > 106.);
    assert_eq!(app.doc["links"][3][4], 1);
    assert_eq!(app.doc["floatingLinks"][0]["target_slot"], 2);
    verify_links(&app.doc)?;
    app.history(false);
    assert_eq!(app.doc, doc);
    for floating in [true, false] {
        let mut blocked = doc.clone();
        if floating {
            blocked["floatingLinks"][0]["target_slot"] = json!(1);
        } else {
            blocked["nodes"][1]["inputs"][1]["link"] = json!(10);
        }
        let mut app = App::new(blocked.clone(), None, String::new());
        let mut edit = app.doc["nodes"][1].clone();
        edit["widgets_values"][0] = json!("target dimensions");
        assert!(app.apply_widgets(1, edit, &old).is_err());
        assert_eq!(app.doc, blocked);
        assert!(app.undo.is_empty());
    }
    Ok(())
}

/// 只对合成种子和文本输出提交一次，不会触发示例中的 RTX 节点。
#[test]
#[ignore = "需要 stage_controls.py 安装的隔离节点"]
fn controls_upstream_manual_seed() -> Result<()> {
    let base = media_server();
    assert_eq!(base, "http://127.0.0.1:18189");
    let catalog = backend::catalog(&base)?;
    let mut doc = json!({"version":0.4,"nodes":[],"links":[]});
    for (class, pos) in [("easy seed", [0., 0.]), ("PreviewAny", [420., 0.])] {
        insert(&mut doc, prompt::create(class, &catalog[class], pos))?;
    }
    connect(&mut doc, (0, 0), (1, 0))?;
    let ctx = Context::default();
    let mut a = App::new(doc, None, base);
    a.catalog = catalog;
    a.repeats = 3;
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let at = point(&a, 100., 82.);
    gesture(&ctx, &mut a, at, at);
    drain_requests(&ctx, &mut a);
    assert_eq!(a.serial, 1, "{}", a.status);
    let values = &a.doc["nodes"][0]["widgets_values"];
    assert_eq!(values[1], "fixed");
    assert_eq!(
        a.gallery.text.get("2"),
        Some(&values[0].to_string()),
        "{}",
        a.status
    );
    assert_eq!(a.repeats, 3);
    Ok(())
}

/// 对真实文件只在内存副本切换分支。仅记录按类型统计的覆盖数。
#[test]
fn controls_local_files() -> Result<()> {
    let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let mut rg = 0;
    let (mut rtx, mut seed, mut unknown, mut protected) = (0, 0, 0, 0);
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&path)?;
        for g in std::iter::once(&doc).chain(subgraphs(&doc)) {
            for (idx, n) in list(&g["nodes"]).iter().enumerate() {
                let meta = crate::controls::editor_meta(n, &V::Null);
                match text(&n["type"]) {
                    crate::controls::RTX
                        if !meta.is_null() && n["widgets_values"][0] == "scale by multiplier" =>
                    {
                        let mut copy = n.clone();
                        copy["widgets_values"][0] = json!("target dimensions");
                        let result =
                            crate::dynamic::changed(g, idx, copy, meta, &prompt::names(n, meta));
                        if list(&n["inputs"])
                            .iter()
                            .any(|p| p["name"] == "resize_type.scale" && !p["link"].is_null())
                        {
                            // 上游仍然控制倍数时，不能静默丢线或把浮点数转接到宽度。
                            assert!(result.unwrap_err().to_string().contains("断开"));
                            protected += 1;
                            continue;
                        }
                        let next = result?;
                        assert_eq!(
                            next["nodes"][idx]["widgets_values"][3],
                            n["widgets_values"][2]
                        );
                        rtx += 1;
                    }
                    crate::controls::EASY if !meta.is_null() && !crate::controls::linked(n) => {
                        let copy = crate::controls::randomize(n)?;
                        assert_eq!(copy["widgets_values"][1], "fixed");
                        seed += 1;
                    }
                    crate::rgseed::CLASS
                        if crate::rgseed::known(n) && !crate::controls::linked(n) =>
                    {
                        let new = crate::rgseed::edit(n, crate::rgseed::Button::Increment, None)?;
                        assert_eq!(new["widgets_values"][0], -2);
                        if n["widgets_values_named"].is_object() {
                            assert_eq!(new["widgets_values_named"]["seed"], -2);
                        }
                        assert_eq!(new["outputs"], n["outputs"]);
                        rg += 1;
                    }
                    crate::controls::EASY | crate::controls::RTX => unknown += 1,
                    _ => {}
                }
            }
        }
    }
    println!(
        "controls_local rtx={rtx} protected={protected} easy={seed} rgthree={rg} skipped={unknown}"
    );
    Ok(())
}

/// 只释放持有的临时副本。原文件、工作流、撤销记录、文本输出需独立存活。
#[test]
fn clear_preview_cache_keeps_document_and_source() -> Result<()> {
    let (ctx, mut a) = setup();
    let source = include_bytes!("../examples/alpha-check.png");
    let (thumb, size) = backend::decode_scaled(source, 128)?;
    let original = crate::gallery::Original::store(source, size)?;
    let temp = original.path.to_path_buf();
    a.gallery
        .insert(&ctx, "2".into(), thumb, Some(original), false);
    a.gallery.text.insert("1".into(), "保留".into());
    a.checkpoint();
    a.edit()["nodes"][0]["title"] = json!("尚未保存");
    let before = a.doc.clone();
    a.busy = true;
    assert!(a.clear_previews().is_err());
    assert!(temp.exists());
    a.busy = false;
    a.clear_previews()?;
    assert!(!temp.exists());
    assert!(a.gallery.nodes.is_empty());
    assert_eq!(a.gallery.text["1"], "保留");
    assert_eq!(a.doc, before);
    assert_eq!(std::fs::read("examples/alpha-check.png")?, source);
    a.history(false);
    assert_eq!(a.doc, a.saved);
    Ok(())
}

/// 经过 egui 触笔、模拟鼠标和编辑器三层。测试同帧内插、接触点隔离及
/// 抬笔时缺失的压力，确保笔尖末尾不会意外盖上满强度圆点。
#[test]
fn mask_pen_pressure_and_rotated_canvas() {
    use egui::TouchPhase::*;
    let (ctx, mut app) = setup();
    let src = image::RgbaImage::from_pixel(170, 320, image::Rgba([3, 4, 5, 255]));
    app.mask = Some(Box::new(mask::Editor::new(src.clone(), V::Null, None)));
    find_shortcut(&ctx, &mut app, Key::R, Modifiers::NONE);
    let target = app.take_blit().unwrap().target;
    assert!((target.aspect_ratio() - 320. / 170.).abs() < 0.001);
    let at = |x: f32, y: f32| target.min + vec2(x, y) * (target.width() / 320.);
    let touch = |id, phase, pos, force| Input::Touch {
        device_id: egui::TouchDeviceId(42),
        id: egui::TouchId(id),
        phase,
        pos,
        force,
    };
    let pointer = |pos, pressed| Input::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    let a = at(50.5, 80.5);
    let b = at(250.5, 80.5);
    tick(
        &ctx,
        &mut app,
        vec![
            touch(1, Start, a, Some(0.25)),
            Input::PointerMoved(a),
            pointer(a, true),
            touch(2, Start, at(50., 150.), Some(1.)),
            touch(2, End, at(50., 150.), None),
            touch(1, Move, b, Some(0.75)),
            Input::PointerMoved(b),
            touch(1, End, b, None),
            pointer(b, false),
            Input::PointerGone,
        ],
    );
    let after = mask_pixels(&app);
    assert_eq!(after.dimensions(), (320, 170));
    let mask = |x, y| 255 - after.get_pixel(x, y)[3];
    assert_eq!(mask(50, 80), 64);
    assert!(mask(150, 80).abs_diff(128) <= 1);
    assert_eq!(mask(250, 80), 191);
    assert_eq!(mask(50, 98), 0);
    assert_eq!(mask(250, 98), 191);
    assert_eq!(mask(50, 150), 0);
    assert!((50..=250).all(|x| mask(x, 80) > 0));
    // 旋转是一条独立历史记录，撤销笔迹不应同时复原方向。
    find_shortcut(&ctx, &mut app, Key::Z, Modifiers::COMMAND);
    assert_eq!(mask_pixels(&app), image::imageops::rotate90(&src));
    find_shortcut(&ctx, &mut app, Key::Z, Modifiers::COMMAND);
    assert_eq!(mask_pixels(&app), src);
    assert!(!app.mask.as_ref().unwrap().dirty());
    for _ in 0..2 {
        find_shortcut(&ctx, &mut app, Key::Y, Modifiers::COMMAND);
    }
    assert_eq!(mask_pixels(&app), after);
    // 原地加压，随后取消触点。下一个鼠标点击须恢复全强度。
    find_shortcut(&ctx, &mut app, Key::P, Modifiers::NONE);
    let c = at(70.5, 130.5);
    tick(
        &ctx,
        &mut app,
        vec![
            touch(3, Start, c, Some(0.)),
            touch(3, Move, c, Some(0.5)),
            touch(3, Cancel, c, None),
            Input::PointerGone,
        ],
    );
    let color = mask_pixels(&app).get_pixel(70, 130).0;
    assert_eq!(color, [129, 40, 44, 255]);
    let d = at(180.5, 130.5);
    gesture(&ctx, &mut app, d, d);
    assert_eq!(mask_pixels(&app).get_pixel(180, 130).0, [255, 76, 82, 255]);
}

/// 真实屏幕坐标回归。右侧按钮不可被固定宽度侧栏裁掉；关闭压感后同样
/// 的笔尖压力应获得完整覆盖，检查点击复选框时没有把输入泄漏给画布。
#[test]
fn mask_flip_button_and_disable_pressure() {
    // 使用实际字体和按钮间距。默认 egui 测试 Context 不含客户端加载的
    // 中文字体，布局高度也与正式窗口不同，固定坐标可能点到另一排控件。
    let ctx = crate::native::Cpu::new().ctx;
    let mut app = App::new(parse(crate::SAMPLE).unwrap(), None, String::new());
    let locate = |app: &mut App, label: &str| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| app.ui(ui));
        out.textures_delta.clear();
        out.shapes
            .iter()
            .find_map(|clipped| {
                let egui::Shape::Text(t) = &clipped.shape else {
                    return None;
                };
                if t.galley.text() != label {
                    return None;
                }
                let rect = t.galley.rect.translate(t.pos.to_vec2());
                assert!(
                    clipped.clip_rect.contains_rect(rect),
                    "{label} 文字超出裁剪范围"
                );
                assert!(rect.right() <= 246.);
                Some(rect.center())
            })
            .unwrap_or_else(|| panic!("未找到 {label}"))
    };
    let src = image::RgbaImage::from_fn(212, 137, |x, y| image::Rgba([x as u8, y as u8, 37, 255]));
    app.mask = Some(Box::new(mask::Editor::new(src.clone(), V::Null, None)));
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    let button = locate(&mut app, "垂直翻转");
    gesture(&ctx, &mut app, button, button);
    assert!(mask_pixels(&app) == image::imageops::flip_vertical(&src));
    let check = locate(&mut app, "笔压控制半径和强度");
    gesture(&ctx, &mut app, check, check);
    let center = app.take_blit().unwrap().target.center();
    let sample = |phase| Input::Touch {
        device_id: egui::TouchDeviceId(1),
        id: egui::TouchId(2),
        phase,
        pos: center,
        force: Some(0.1),
    };
    tick(
        &ctx,
        &mut app,
        vec![
            sample(egui::TouchPhase::Start),
            sample(egui::TouchPhase::End),
        ],
    );
    assert_eq!(mask_pixels(&app).get_pixel(106, 68)[3], 0);
}

/// 模拟不同连接乱序交付。提交较早的任务实际晚启动，应拿到预览权。
/// 已经结束的优先任务即便下载较慢，也不能把旧结果重新放进画布。
#[test]
fn front_queue_uses_execution_order_for_previews() {
    let (ctx, mut a) = setup();
    a.serial = 3;
    a.runs.extend([
        (1, "running".into()),
        (2, "tail".into()),
        (3, "front".into()),
    ]);
    for (seq, stamp, name) in [(1, 100, "first"), (3, 200, "priority"), (2, 300, "last")] {
        a.run_event(&ctx, seq, Event::Started(stamp));
        a.run_event(&ctx, seq, Event::Text("7".into(), name.into()));
        assert_eq!(a.gallery.text["7"], name);
    }
    a.run_event(&ctx, 3, Event::Started(200));
    a.run_event(&ctx, 3, Event::Text("7".into(), "late".into()));
    assert_eq!(a.gallery.text["7"], "last");
    a.open(None).unwrap();
    a.run_event(&ctx, 2, Event::Started(400));
    a.run_event(&ctx, 2, Event::Text("7".into(), "stale".into()));
    assert!(a.gallery.text.is_empty());
    find_shortcut(
        &ctx,
        &mut a,
        Key::Enter,
        Modifiers::COMMAND | Modifiers::SHIFT | Modifiers::ALT,
    );
    assert_eq!(a.serial, 3);
}

/// 等待 POST 确认后才下一个请求。后端用合成短等待节点占用执行槽，
/// 不依赖用户模型、服务端已有任务或网络速度控制排队顺序。
#[test]
#[ignore = "仅限装有 better_queue_fixture 的隔离测试服务"]
fn priority_upstream_batch_interrupt_and_preview() -> Result<()> {
    let base = media_server();
    assert_eq!(base, "http://127.0.0.1:18189");
    let catalog = backend::catalog(&base)?;
    let mut doc = json!({"version":0.4,"nodes":[],"links":[]});
    for (class, pos) in [
        ("BetterTestQueueMarker", [0., 0.]),
        ("PreviewAny", [440., 0.]),
    ] {
        ensure!(catalog[class].is_object(), "缺少队列测试节点");
        insert(&mut doc, prompt::create(class, &catalog[class], pos))?;
    }
    connect(&mut doc, (0, 0), (1, 0))?;
    let mut cpu = crate::native::Cpu::new();
    // tick 只测试命中，主动丢弃纹理增量。离屏截图必须独立创建图集，
    // 否则第一帧的字体和白色纹素从未送达软件光栅器，会导出纯黑图。
    let ctx = crate::native::Cpu::new().ctx;
    let mut a = App::new(doc, None, base.clone());
    let consume = |a: &mut App| -> Result<()> {
        let e = a.rx.recv_timeout(Duration::from_secs(25))?;
        a.event(&ctx, e);
        Ok(())
    };
    for (marker, delay, count, front) in [
        ("正在运行", 8000, 1, false),
        ("最后执行", 450, 1, false),
        ("优先批次", 350, 2, true),
    ] {
        a.doc["nodes"][0]["widgets_values"] = json!([marker, delay]);
        a.repeats = count;
        let mods = if front {
            Modifiers::COMMAND | Modifiers::SHIFT
        } else {
            Modifiers::COMMAND
        };
        find_shortcut(&ctx, &mut a, Key::Enter, mods);
        tick(
            &ctx,
            &mut a,
            vec![Input::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        while a.busy {
            consume(&mut a)?;
        }
        assert!(!a.runs.is_empty(), "{}", a.status);
    }
    assert_eq!(a.serial, 4);
    let rows = a.jobs.test_queue(&ctx, &base)?;
    let expected = [1, 4, 3, 2].map(|seq| a.runs[&seq].clone());
    assert_eq!(rows, expected);
    // 给另一个窗口的等待 ID 列表，不能影响正在执行的任务。
    assert!(jobs::interrupt_owned(&base, &expected[1..]).is_err());
    a.canvas.fit = true;
    cpu.snapshot(
        &mut a,
        Some(std::path::Path::new("target/priority-window.png")),
    )?;
    find_shortcut(
        &ctx,
        &mut a,
        Key::Enter,
        Modifiers::COMMAND | Modifiers::ALT,
    );
    while a.working() {
        consume(&mut a)?;
    }
    // 先按服务端时间排序，保留重复事件以检测重复通知。
    let order = &mut a.test_run_starts;
    order.sort_unstable();
    assert_eq!(order.iter().map(|p| p.1).collect::<Vec<_>>(), [1, 4, 3, 2]);
    assert_eq!(a.serial, 4);
    assert_eq!(a.last_output, 2);
    assert_eq!(a.gallery.text["2"], "最后执行");
    jobs::test_sorted_history(&base, &expected)?;
    println!(
        "queue_order=1,4,3,2 interrupted=1 priority_batch=2 last_preview=2 foreign_cancel=refused"
    );
    Ok(())
}

/// 按住再释放鼠标走与桌面一致的输入路径。一次切换必须同时改变目标模式，
/// 且撤销、重做不留下旧弹窗或额外历史项。
#[test]
fn switch_canvas_one_click() -> Result<()> {
    let ctx = Context::default();
    let mut a = App::new(
        parse(include_str!("../examples/status-switch.json"))?,
        None,
        String::new(),
    );
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let old = a.doc.clone();
    let row = point(&a, 565., 314.);
    gesture(&ctx, &mut a, row, row);
    assert_eq!(a.doc["nodes"][2]["widgets_values"][0], true);
    assert_eq!(a.doc["nodes"][1]["mode"], 0);
    assert!(a.widget.is_none());
    assert_eq!(a.undo.len(), 1);
    a.history(false);
    assert_eq!(a.doc, old);
    a.history(true);
    assert_eq!(a.doc["nodes"][1]["mode"], 0);
    Ok(())
}

/// 比较线的移动和批次选择属于查看状态，不应移动节点、创建历史或修改工作流。
#[test]
fn compare_canvas_split_and_batches() -> Result<()> {
    let ctx = Context::default();
    let mut a = App::new(parse(crate::COMPARE)?, None, String::new());
    for i in 0..3 {
        a.gallery.insert(
            &ctx,
            "6".into(),
            egui::ColorImage::filled([4, 4], egui::Color32::RED),
            None,
            i > 0,
        );
    }
    a.gallery.compared("6".into(), 1, 2);
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let origin = point(&a, 1100., 320.);
    let end = point(&a, 1300., 320.);
    gesture(&ctx, &mut a, origin, end);
    assert!(a.gallery.comparisons["6"].split.get() > 0.75);
    let nav = point(&a, 1365., 180.);
    gesture(&ctx, &mut a, nav, nav);
    assert_eq!(a.gallery.comparisons["6"].selected.get(), [0, 1]);
    assert_eq!(a.doc, a.saved);
    assert!(a.undo.is_empty());
    a.clear_previews()?;
    assert!(a.gallery.comparisons.is_empty());
    Ok(())
}

/// 现代工作流重存后可省略未接线的控件端口。用仅有值数组的节点
/// 验证两个多行框的键序、中文组字与焦点切换，旧的已连接值不可编辑。
#[test]
fn assist_inline_slots_ime_and_link_guard() -> Result<()> {
    use egui::ImeEvent;
    let ctx = Context::default();
    let mut doc = parse(include_str!("../examples/assistant.json"))?;
    let mut n = doc["nodes"][2].take();
    n["inputs"] = json!([]);
    n["pos"] = json!([0, 0]);
    n["widgets_values_named"] = json!({"private":"keep"});
    let mut a = App::new(
        json!({"nodes":[n],"links":[],"version":0.4}),
        None,
        String::new(),
    );
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    assert_eq!(a.canvas.fields.len(), 2);
    assert!(a.canvas.fields[0].rect.bottom() < a.canvas.fields[1].rect.top());
    let original = a.doc.clone();
    inline_click(&ctx, &mut a, 0, 2);
    find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
    tick(
        &ctx,
        &mut a,
        vec![Input::Ime(ImeEvent::Preedit {
            text: "shan".into(),
            active_range_chars: None,
        })],
    );
    assert_eq!(original, a.doc);
    tick(
        &ctx,
        &mut a,
        vec![Input::Ime(ImeEvent::Commit("山水".into()))],
    );
    assert_eq!(
        a.doc["nodes"][0]["widgets_values_named"]["custom_rule_content"],
        "山水"
    );
    find_shortcut(&ctx, &mut a, Key::Escape, Modifiers::NONE);
    inline_click(&ctx, &mut a, 0, 3);
    find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
    tick(&ctx, &mut a, vec![Input::Paste("近景\n远景".into())]);
    assert_eq!(a.doc["nodes"][0]["widgets_values"][2], "山水");
    assert_eq!(
        a.doc["nodes"][0]["widgets_values_named"]["user_prompt"],
        "近景\n远景"
    );
    assert_eq!(a.doc["nodes"][0]["widgets_values_named"]["private"], "keep");
    let at = a.canvas.fields[1].rect.center();
    a.edit()["nodes"][0]["inputs"] =
        json!([{"name":"user_prompt","type":"STRING","widget":{"name":"user_prompt"},"link":7}]);
    tick(&ctx, &mut a, vec![]);
    assert!(a.inline.is_none() && a.widget.is_none());
    gesture(&ctx, &mut a, at, at);
    assert!(a.inline.is_none() && a.widget.is_none());
    assert_eq!(a.canvas.fields.len(), 1);
    Ok(())
}

/// 从实际排版结果取属性按钮的中心点，避免用固定的 DPI 和中文字体宽度猜坐标。
fn board_control(ctx: &Context, a: &mut App, label: &str) -> Pos2 {
    text_control(ctx, a, label, 1100.)
}
pub(super) fn text_control(ctx: &Context, a: &mut App, label: &str, min_x: f32) -> Pos2 {
    let raw = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
        ..Default::default()
    };
    let mut frame = ctx.run_ui(raw, |ui| a.ui(ui));
    frame.textures_delta.clear();
    frame
        .shapes
        .iter()
        // 提示语可能也写有「多选」「取消」等按钮文字。优先完整匹配，
        // 带计数和动态后缀的控件仍允许按子串定位。相同优先级保持绘制顺序。
        .filter_map(|shape| {
            if let egui::Shape::Text(t) = &shape.shape
                && t.pos.x > min_x
                && t.galley.text().contains(label)
            {
                return Some(t);
            }
            None
        })
        .min_by_key(|t| t.galley.text() != label)
        .map(|t| t.pos + t.galley.size() * 0.5)
        .unwrap_or_else(|| panic!("未找到控件 {label}"))
}

#[test]
fn board_selection_edit_history_and_resize() -> Result<()> {
    let mut doc = parse(include_str!("../examples/board.json"))?;
    let n = &mut doc["nodes"][0];
    n["size"][1] = json!(1165550.125);
    n["widgets_values_named"] = json!({"selection_data":n["widgets_values"][0],"filter_data":n["widgets_values"][1],"danbooru_gallery_widget":"","unknown":13});
    let ctx = Context::default();
    let mut a = App::new(doc.clone(), None, String::new());
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    assert!(a.canvas.zoom > 0.6);
    assert_eq!(a.doc, doc);
    // 第一次拖动必须从显示高度起算。撤销应恢复文件原尺寸，视图仍可用。
    let at = point(&a, 426., 934.);
    gesture(&ctx, &mut a, at, at + vec2(20., -55.));
    assert!((830.0..938.).contains(&num(&a.doc["nodes"][0]["size"][1])));
    a.history(false);
    assert_eq!(a.doc, doc);
    let pt = point(&a, 110., 175.);
    gesture(&ctx, &mut a, pt, pt);
    assert!(a.inspector && a.widget.is_none());
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    assert_eq!(a.doc, doc);
    let data =
        |a: &App| serde_json::from_str::<V>(text(&a.doc["nodes"][0]["widgets_values"][0])).unwrap();
    let before = data(&a);
    let click = |a: &mut App, label: &str| {
        let pt = board_control(&ctx, a, label);
        gesture(&ctx, a, pt, pt);
    };
    click(&mut a, "↓");
    assert_eq!(data(&a)["selections"][0], before["selections"][1]);
    assert_eq!(data(&a)["selections"][1], before["selections"][0]);
    let moved = a.doc.clone();
    a.history(false);
    assert_eq!(a.doc, doc);
    a.history(true);
    assert_eq!(a.doc, moved);
    click(&mut a, "添加文字条目");
    assert_eq!(list(&data(&a)["selections"]).len(), 3);
    click(&mut a, "移除");
    assert_eq!(list(&data(&a)["selections"]).len(), 2);
    click(&mut a, "蓝天");
    tick(&ctx, &mut a, vec![Input::Paste("晨雾".into())]);
    let updated = data(&a);
    assert!(text(&updated["selections"][0]["prompt"]).contains("晨雾"));
    assert_eq!(updated["selections"][0]["image_url"], "fixture:sky");
    let n = &a.doc["nodes"][0];
    assert_eq!(
        n["widgets_values_named"]["selection_data"],
        n["widgets_values"][0]
    );
    assert_eq!(n["widgets_values_named"]["unknown"], 13);
    assert_eq!(n["widgets_values"][1], doc["nodes"][0]["widgets_values"][1]);
    assert_eq!(a.doc, parse(&a.doc.to_string())?);
    Ok(())
}

#[test]
fn board_local_fit_read_only() -> Result<()> {
    let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let mut checked = 0;
    for entry in std::fs::read_dir(folder)? {
        let file = entry?.path();
        if !file
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = crate::graph::load(&file)?;
        for n in list(&doc["nodes"]) {
            if n["type"] != crate::board::CLASS || crate::board::size(n) == pair(&n["size"]) {
                continue;
            }
            let ctx = Context::default();
            let mut a = App::new(doc.clone(), None, String::new());
            for _ in 0..3 {
                tick(&ctx, &mut a, vec![]);
            }
            let [x, y] = pair(&n["pos"]);
            let [w, h] = crate::board::size(n);
            let screen = Rect::from_min_max(pos2(0., 48.), pos2(1440., 868.));
            assert!(
                screen.contains(point(&a, x, y - 30.)) && screen.contains(point(&a, x + w, y + h))
            );
            assert_eq!(doc, a.doc);
            let old_zoom = ((900.0_f32 - 80. - 92.) / (pair(&n["size"])[1] + 30.)).max(0.005);
            assert!(a.canvas.zoom > old_zoom);
            println!(
                "board_fit old_zoom_max={old_zoom:.3} new_zoom={:.3} original_height={:.3} visible_height={h} unchanged=true submitted=0",
                a.canvas.zoom,
                pair(&n["size"])[1]
            );
            checked += 1;
        }
    }
    println!("board_local adjusted={checked}");
    Ok(())
}

#[test]
fn history_selection_uses_identity_after_reorder_and_delete() {
    let (_, mut a) = setup();
    let original = a.doc.clone();
    a.checkpoint();
    // 模拟同一次历史事务中节点发生重排和类型替换。选区最后一项是属性面板焦点。
    let nodes = a.edit()["nodes"].as_array_mut().unwrap();
    nodes.swap(0, 2);
    nodes[1]["type"] = json!("ChangedClass");
    nodes.pop();
    a.canvas.selected = vec![0, 1, 2];
    a.history(false);
    assert_eq!(a.doc, original);
    assert_eq!(a.canvas.selected, [2, 0]);
    a.canvas.selected.push(list(&original["nodes"]).len() - 1);
    a.history(true);
    assert_eq!(a.canvas.selected, [0, 2]);
}

#[test]
fn batch_io_source_jump_and_offline_switches() -> Result<()> {
    let ctx = Context::default();
    let doc = parse(include_str!("../examples/batch-text.json"))?;
    for (idx, j, target) in [(1, 5, 0), (5, 0, 4), (5, 1, 1)] {
        let mut a = App::new(doc.clone(), None, String::new());
        for _ in 0..3 {
            tick(&ctx, &mut a, vec![]);
        }
        let n = &a.g()["nodes"][idx];
        let [x, y] = pair(&n["pos"]);
        let offset = if idx == 1 { 2 } else { 1 };
        let at = point(&a, x + 135., y + 15. + 22. * (j + offset) as f32);
        gesture(&ctx, &mut a, at, at);
        assert_eq!(a.canvas.selected, [target]);
        assert!(a.widget.is_none() && a.undo.is_empty() && a.doc == doc);
    }
    let colors = parse(include_str!("../examples/color-match.json"))?;
    let mut a = App::new(colors.clone(), None, String::new());
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let at = point(&a, 549., 204. + 15. + 22. * 4.);
    gesture(&ctx, &mut a, at, at);
    let n = &a.doc["nodes"][2];
    assert_eq!(n["widgets_values"][2], false);
    assert_eq!(n["widgets_values_named"]["multithread"], false);
    a.history(false);
    assert_eq!(a.doc, colors);
    let m = crate::controls::editor_meta(&colors["nodes"][2], &V::Null);
    assert_eq!(prompt::options(prompt::spec(m, "method")).len(), 7);
    Ok(())
}

/// JSON 编辑不应改写键序、浮点表示或相邻的种子，未完成的草稿也应能直接另存。
#[test]
fn json_page_body_history_and_ports() -> Result<()> {
    let original = parse(include_str!("../examples/json-page.json"))?;
    let mut a = App::new(original.clone(), None, String::new());
    let ctx = Context::default();
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    assert_eq!(a.canvas.fields.len(), 1);
    inline_click(&ctx, &mut a, 0, 0);
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("draft.json");
    for body in [
        "{\n  \"key\": ]",
        "{\n \"河流\": 1.00, \"色彩\": \"浅蓝\" \n}",
    ] {
        find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
        tick(&ctx, &mut a, vec![Input::Paste(body.into())]);
        find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
        find_shortcut(&ctx, &mut a, Key::ArrowUp, Modifiers::COMMAND);
        let n = &a.doc["nodes"][0];
        assert_eq!(n["widgets_values"], json!([body, "", -1]));
        assert_eq!(n["widgets_values_named"]["json_text"], body);
        save(&a.doc, &path)?;
        assert_eq!(load(&path)?, a.doc);
    }
    assert_eq!(a.undo.len(), 1);
    find_shortcut(&ctx, &mut a, Key::Escape, Modifiers::NONE);
    find_shortcut(&ctx, &mut a, Key::Z, Modifiers::COMMAND);
    assert_eq!(a.doc, original);
    a.edit()["nodes"][0]["inputs"][0]["link"] = json!(7);
    tick(&ctx, &mut a, vec![]);
    assert!(a.canvas.fields.is_empty());
    Ok(())
}

/// 具名副本刻意按字母排序，切换 verify 时 delete_sources 必须保留原值。
#[test]
fn saved_controls_order_and_wires() -> Result<()> {
    use crate::{controls::editor_meta, saved_widgets::offline};
    let doc = parse(include_str!("../examples/saved-controls.json"))?;
    assert!(prompt::compile(&doc, &json!({})).is_err());
    let mut n = doc["nodes"][0].clone();
    let m = offline(&n).context("未识别清单")?;
    let keys = prompt::names(&n, m);
    assert_eq!(keys, prompt::names(&n, &V::Null));
    assert_eq!(
        &keys[4..7],
        ["delete_sources", "verify", "skip_signature_check"]
    );
    let live = json!({"H3ConcatManifest":{"input":{"required":{"other":["STRING"]}}}});
    assert_eq!(*editor_meta(&n, &live), live["H3ConcatManifest"]);
    n["widgets_values"][5] = json!(true);
    prompt::sync_named(&mut n, &V::Null);
    assert_eq!(n["widgets_values_named"]["verify"], true);
    assert_eq!(n["widgets_values_named"]["delete_sources"], false);
    n["widgets_values"][4] = json!(true);
    assert!(crate::h3::hint(&n, &keys, &n["widgets_values"]).unwrap().1);
    n["inputs"][5]["link"] = json!(7);
    assert!(crate::h3::hint(&n, &keys, &n["widgets_values"]).is_none());
    let form = || crate::multiline::Layout::read(&n, m, 80.).unwrap();
    assert!(form().height - form().rows.last().unwrap().y > 35.);
    n["widgets_values"][1] = json!("  ");
    assert!(
        crate::multiline::Layout::read(&n, m, 80.).unwrap().rows[1]
            .hint
            .is_none()
    );
    n["widgets_values"][1] = json!("{\n]");
    assert!(
        crate::multiline::Layout::read(&n, m, 80.).unwrap().rows[1]
            .hint
            .as_ref()
            .unwrap()
            .contains("第 2 行")
    );
    for mut bad in [n.clone(), doc["nodes"][1].clone()] {
        let mut swapped = bad.clone();
        swapped["inputs"].as_array_mut().unwrap().swap(1, 2);
        assert!(offline(&swapped).is_none());
        bad["widgets_values_named"]["extra"] = json!("extra");
        assert!(offline(&bad).is_none());
    }
    n["widgets_values"][4] = json!(1);
    assert!(offline(&n).is_none());
    let mut llm = doc["nodes"][1].clone();
    assert_eq!(
        &prompt::names(&llm, &V::Null)[6..],
        ["seed", "control_after_generate"]
    );
    llm["widgets_values"][7] = json!("custom");
    assert!(offline(&llm).is_none());
    Ok(())
}

/// 模拟真实点击和快捷键，逐一检查具名和位置表示、相邻布尔值、大整数与撤销。
#[test]
fn saved_controls_inline_history() -> Result<()> {
    let original = parse(include_str!("../examples/saved-controls.json"))?;
    let mut a = App::new(original.clone(), None, String::new());
    let ctx = Context::default();
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("draft.json");
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    assert_eq!(a.canvas.fields.len(), 3);
    for (idx, slot, key) in [
        (0, 1, "manifest_json"),
        (1, 1, "custom_prompt"),
        (1, 2, "system_prompt"),
    ] {
        inline_click(&ctx, &mut a, idx, slot);
        find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
        let body = "{\n \"草稿\": 1.00,";
        tick(&ctx, &mut a, vec![Input::Paste(body.into())]);
        if idx == 0 {
            find_shortcut(&ctx, &mut a, Key::A, Modifiers::COMMAND);
            find_shortcut(&ctx, &mut a, Key::ArrowUp, Modifiers::COMMAND);
        }
        find_shortcut(&ctx, &mut a, Key::Escape, Modifiers::NONE);
        let mut expected = original.clone();
        expected["nodes"][idx]["widgets_values"][slot] = json!(body);
        expected["nodes"][idx]["widgets_values_named"][key] = json!(body);
        save(&a.doc, &path)?;
        assert_eq!(load(&path)?, expected);
        find_shortcut(&ctx, &mut a, Key::Z, Modifiers::COMMAND);
        assert_eq!(a.doc, original);
        tick(&ctx, &mut a, vec![]);
    }
    Ok(())
}

/// 本机样本只做内存内重排和还原。日志中只留计数，不显示用户路径和正文。
#[test]
fn saved_controls_real_roundtrip() -> Result<()> {
    let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let (mut count, mut fields, mut wired) = (0, 0, 0);
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let doc = load(&path)?;
        for g in std::iter::once(&doc).chain(subgraphs(&doc)) {
            for n in list(&g["nodes"]) {
                let Some(m) = crate::saved_widgets::offline(n) else {
                    continue;
                };
                let keys = prompt::names(n, m);
                let mut copy = n.clone();
                if let Some(o) = copy["widgets_values_named"].as_object_mut() {
                    o.sort_keys();
                    ensure!(prompt::names(&copy, &V::Null) == keys, "字段顺序错位");
                    prompt::sync_named(&mut copy, &V::Null);
                    ensure!(copy == *n, "具名值与数组不匹配");
                }
                count += 1;
                fields += keys.len();
                wired += list(&n["inputs"])
                    .iter()
                    .filter(|p| p["widget"].is_object() && !p["link"].is_null())
                    .count();
            }
        }
    }
    println!("saved_local nodes={count} fields={fields} wired={wired} submitted=0");
    Ok(())
}

fn rgseed_sample() -> Result<V> {
    let mut doc = parse(include_str!("../examples/rgseed.json"))?;
    // 仅测试时收窄随机区间，使随机和首次递增可与浏览器逐次比对。
    let p = &mut doc["nodes"][0]["properties"];
    p["randomMin"] = json!(41);
    p["randomMax"] = json!(42);
    Ok(doc)
}

#[test]
fn rgseed_submission_and_nested_paths() -> Result<()> {
    use crate::rgseed::*;
    let mut doc = rgseed_sample()?;
    let mut history = History::new();
    for (cmd, expected) in [(-1, 41), (-2, 42), (-2, 43), (-3, 42), (99, 99), (-1, 41)] {
        let n = &mut doc["nodes"][0];
        n["widgets_values"][0] = json!(cmd);
        n["widgets_values_named"]["seed"] = json!(cmd);
        let mut metadata = doc.clone();
        let mut api = json!({"1":{"class_type":CLASS,"inputs":{"seed":cmd}}});
        let used = prepare(&mut metadata, &mut api, &history)?;
        assert_eq!(
            metadata["nodes"][0]["widgets_values_named"]["seed"],
            expected
        );
        assert_eq!(metadata["nodes"][0]["widgets_values"][0], expected);
        assert_eq!(api["1"]["inputs"]["seed"], expected);
        assert_eq!(doc["nodes"][0]["widgets_values"][0], cmd);
        history.extend(used);
    }
    let n = &doc["nodes"][0];
    let mut nested = json!({"nodes":[n,{"id":4,"type":"sg"},{"id":5,"type":"sg"}],
        "definitions":{"subgraphs":[{"id":"sg","nodes":[n]}]}});
    let entry = json!({"class_type":CLASS,"inputs":{"seed":-2}});
    let mut api =
        json!({"1":{"class_type":CLASS,"inputs":{"seed":["9",0]}},"4:1":entry,"5:1":entry});
    nested["definitions"]["subgraphs"][0]["nodes"][0]["widgets_values"][0] = json!(-2);
    history.insert(("sg".to_owned(), "1".to_owned()), 84);
    let used = prepare(&mut nested, &mut api, &history)?;
    assert_eq!(used.len(), 1);
    assert_eq!(api["4:1"]["inputs"]["seed"], 85);
    assert_eq!(api["4:1"], api["5:1"]);
    assert_eq!(api["1"]["inputs"]["seed"], json!(["9", 0]));
    assert_eq!(nested["nodes"][0], *n);
    Ok(())
}

#[test]
fn rgseed_pointer_and_undo() -> Result<()> {
    let ctx = Context::default();
    let mut app = App::new(rgseed_sample()?, None, String::new());
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    let before = app.doc.clone();
    for (y, expected) in [(82., 41), (60., -1), (104., -1), (104., 73)] {
        if expected == 73 {
            let g = &app.doc;
            app.gallery.seeds.insert((key(&g["id"]), "1".into()), 73);
        }
        let pos = point(&app, 100., y);
        gesture(&ctx, &mut app, pos, pos);
        assert_eq!(
            app.doc["nodes"][0]["widgets_values"][0], expected,
            "button {y}"
        );
        assert_eq!(
            app.doc["nodes"][0]["widgets_values_named"]["seed"],
            expected
        );
    }
    app.history(false);
    assert_eq!(app.doc, before);
    Ok(())
}

#[test]
#[ignore = "仅连接 stage_rg.py 的隔离测试服务"]
fn rgseed_upstream() -> Result<()> {
    let base = media_server();
    assert_eq!(base, "http://127.0.0.1:18189");
    let catalog = backend::catalog(&base)?;
    assert_eq!(
        catalog[crate::rgseed::CLASS]["python_module"],
        "custom_nodes.better_rg_fixture"
    );
    let ctx = Context::default();
    let mut a = App::new(rgseed_sample()?, None, base);
    a.catalog = catalog;
    a.action(Action::RgSeed(0, crate::rgseed::Button::Increment))?;
    let before = a.doc.clone();
    assert_eq!(
        prompt::compile(&before, &a.catalog)?["1"]["inputs"],
        json!({"seed":-2})
    );
    a.repeats = 3;
    a.enqueue(false);
    drain_requests(&ctx, &mut a);
    assert_eq!(a.serial, 3, "{}", a.status);
    assert_eq!(
        a.gallery.text.get("2").map(String::as_str),
        Some("43"),
        "{}",
        a.status
    );
    assert_eq!(a.doc, before);
    a.action(Action::RgSeed(0, crate::rgseed::Button::Last))?;
    assert_eq!(a.doc["nodes"][0]["widgets_values"][0], 43);
    Ok(())
}

/// 分镜在工作线程产生候选。验证显式放弃、采用和应用三个时点的文档边界。
#[test]
fn director_shots_pointer_preview_undo() -> Result<()> {
    let ctx = Context::default();
    let mut a = App::new(
        parse(include_str!("../examples/director-shots.json"))?,
        None,
        String::new(),
    );
    a.open_director()?;
    a.attach_director(&ctx, &["examples/shot-demo.mp4".into()], false)?;
    let original = a.doc.clone();
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    for label in ["等分", "放弃分镜", "本地分镜", "采用分镜"] {
        let at = text_control(&ctx, &mut a, label, 0.);
        gesture(&ctx, &mut a, at, at);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while a.director.as_ref().unwrap().pending_shots() {
            tick(&ctx, &mut a, vec![]);
            ensure!(std::time::Instant::now() < until, "后台分析超时");
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        assert_eq!(a.doc, original);
    }
    let at = text_control(&ctx, &mut a, "应用到节点", 1000.);
    gesture(&ctx, &mut a, at, at);
    assert!(a.director.is_none(), "{}", a.status);
    let root: V = serde_json::from_str(text(&a.doc["nodes"][0]["widgets_values"][11]))?;
    assert_eq!(
        list(&root["segments"])
            .iter()
            .map(|c| c["length"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [20, 24, 28]
    );
    a.history(false);
    assert_eq!(a.doc, original);
    Ok(())
}

/// 用真实按钮重排后删除当前段。剩余素材编号不变，应用前不触及原节点。
#[test]
fn director_multisource_pointer_move_remove_undo() -> Result<()> {
    let ctx = Context::default();
    let mut a = App::new(
        parse(include_str!("../examples/director-multi.json"))?,
        None,
        String::new(),
    );
    let original = a.doc.clone();
    a.open_director()?;
    a.attach_director(
        &ctx,
        &["examples/timing.mp4".into(), "examples/timing-b.mp4".into()],
        false,
    )?;
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    for label in ["后移", "删除本段"] {
        let at = text_control(&ctx, &mut a, label, 0.);
        gesture(&ctx, &mut a, at, at);
        assert_eq!(a.doc, original);
    }
    let at = text_control(&ctx, &mut a, "应用到节点", 1000.);
    gesture(&ctx, &mut a, at, at);
    assert!(a.director.is_none(), "{}", a.status);
    let v = &a.doc["nodes"][0]["widgets_values"];
    let root: V = serde_json::from_str(text(&v[11]))?;
    assert_eq!(v[10], 13);
    assert_eq!(root["video"]["frameMap"][0], json!({"clip":1,"frame":7}));
    assert_eq!(root["video"]["frameMap"][6], json!({"clip":0,"frame":13}));
    assert_eq!(root["segments"][1]["start"], 6);
    a.history(false);
    assert_eq!(a.doc, original);
    Ok(())
}

/// 在裁过的工作流再次裁剪，验证预览步进使用逻辑帧，撤销恢复最初映射。
#[test]
fn director_reel_pointer_seek_trim_and_undo() -> Result<()> {
    let ctx = Context::default();
    let mut a = App::new(
        parse(include_str!("../examples/director-reel.json"))?,
        None,
        String::new(),
    );
    let original = a.doc.clone();
    a.open_director()?;
    a.attach_director(&ctx, &["examples/timing.mp4".into()], false)?;
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    for label in ["下一帧", "设入点", "保留选区", "释放预览"] {
        let at = text_control(&ctx, &mut a, label, 0.);
        gesture(&ctx, &mut a, at, at);
        assert_eq!(a.doc, original);
    }
    let at = text_control(&ctx, &mut a, "应用到节点", 1000.);
    gesture(&ctx, &mut a, at, at);
    assert!(a.director.is_none(), "{}", a.status);
    let v = &a.doc["nodes"][0]["widgets_values"];
    let root: V = serde_json::from_str(text(&v[11]))?;
    assert_eq!(v[10], 11);
    assert_eq!(root["video"]["frameMap"][0]["frame"], 3);
    assert_eq!(root["segments"][1]["start"], 4);
    a.history(false);
    assert_eq!(a.doc, original);
    Ok(())
}

/// 通过画布的实际下拉动作进入源视频，切分后一次撤销恢复空工作区。
/// 未加载素材的 389 帧占位也必须遵守固定区间，不能重排成生成时长。
#[test]
fn director_video_pointer_split_undo() -> Result<()> {
    let ctx = Context::default();
    let mut a = App::new(
        parse(include_str!("../examples/director.json"))?,
        None,
        String::new(),
    );
    let doc = a.doc.clone();
    let mut n = doc["nodes"][0].clone();
    n["widgets_values"][0] =
        crate::prompt::options(crate::prompt::spec(&crate::director::META, "task_type"))[3].clone();
    a.apply_widgets(0, n, &crate::director::names())?;
    a.action(Action::StepChoice(0, 0, 1))?;
    let before = a.doc.clone();
    assert!(text(&before["nodes"][0]["widgets_values"][0]).starts_with("v2v"));
    a.open_director()?;
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let at = text_control(&ctx, &mut a, "切分", 0.);
    gesture(&ctx, &mut a, at, at);
    assert_eq!(a.doc, before);
    let at = text_control(&ctx, &mut a, "应用到节点", 1000.);
    gesture(&ctx, &mut a, at, at);
    assert!(a.director.is_none(), "{}", a.status);
    let values = &a.doc["nodes"][0]["widgets_values"];
    let root: V = serde_json::from_str(text(&values[11]))?;
    assert_eq!(list(&root["segments"]).len(), 2);
    let total = values[10].as_u64().unwrap();
    assert_eq!(root["segments"][0]["length"], total / 2);
    assert_eq!(root["segments"][1]["length"], total - total / 2);
    a.history(false);
    assert_eq!(a.doc, before);
    a.history(false);
    a.history(false);
    assert_eq!(a.doc, doc);
    Ok(())
}

/// 指针操作交换首尾素材后，检查两个执行表示和整次撤销。不会请求图片。
#[test]
fn director_stills_pointer_swap_undo() -> Result<()> {
    let ctx = Context::default();
    let mut a = App::new(
        parse(include_str!("../examples/director-stills.json"))?,
        None,
        String::new(),
    );
    let doc = a.doc.clone();
    a.open_director()?;
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    for label in ["交换首尾帧", "应用到节点"] {
        let at = text_control(&ctx, &mut a, label, 300.);
        gesture(&ctx, &mut a, at, at);
    }
    assert!(a.director.is_none());
    let t: V = serde_json::from_str(text(&a.doc["nodes"][0]["widgets_values"][11]))?;
    assert_eq!(t["shots"][0]["startImage"]["imageFile"], "coast-end.png");
    assert_eq!(t["segments"][0]["endImage"]["imageFile"], "alpha-check.png");
    assert_eq!(t["keyframes"][1]["imageFile"], "alpha-check.png");
    a.history(false);
    assert_eq!(a.doc, doc);
    Ok(())
}

#[test]
fn director_canvas_drag_apply_cancel_undo() -> Result<()> {
    let ctx = Context::default();
    let mut a = App::new(
        parse(include_str!("../examples/director.json"))?,
        None,
        String::new(),
    );
    let original = a.doc.clone();
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    // 进入画布第二段，改变时长并把该段拖到最后。预览草稿不写入文档。
    let row = point(&a, 220., 750.);
    gesture(&ctx, &mut a, row, row);
    assert!(a.director.is_some(), "{}", a.status);
    let click = |a: &mut App, at| gesture(&ctx, a, at, at);
    let _ = text_control(&ctx, &mut a, "片段 02", 300.);
    let at = text_control(&ctx, &mut a, "10 秒", 300.);
    click(&mut a, at);
    assert_eq!(a.doc, original);
    gesture(&ctx, &mut a, pos2(580., 115.), pos2(1320., 115.));
    let at = text_control(&ctx, &mut a, "应用到节点", 1000.);
    click(&mut a, at);
    assert!(a.director.is_none(), "{}", a.status);
    let values = &a.doc["nodes"][0]["widgets_values"];
    let root: V = serde_json::from_str(text(&values[11]))?;
    assert_eq!(root["segments"][2]["frameCount"], 243);
    assert_eq!(values[10], 542);
    let after = a.doc.clone();
    a.history(false);
    assert_eq!(a.doc, original);
    a.history(true);
    assert_eq!(a.doc, after);
    a.open_director()?;
    tick(&ctx, &mut a, vec![]);
    for label in ["15 秒", "取消"] {
        let at = text_control(&ctx, &mut a, label, 300.);
        click(&mut a, at);
    }
    assert!(a.director.is_none());
    assert_eq!(a.doc, after);
    Ok(())
}

/// 通过两次标签切换和真实的 egui 输出命令传递数据，不碰系统剪贴板。
#[test]
fn clipboard_across_tabs_undo_and_reopen() -> Result<()> {
    let (ctx, mut a) = setup();
    a.open(None)?;
    let blank = a.doc.clone();
    a.open(Some("examples/routed-subgraph.json".into()))?;
    let original = a.doc.clone();
    a.canvas.selected = (0..list(&a.doc["nodes"]).len()).collect();
    let mut frame = ctx.run_ui(
        RawInput {
            events: vec![Input::Copy],
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            ..Default::default()
        },
        |ui| a.ui(ui),
    );
    frame.textures_delta.clear();
    let data = frame
        .platform_output
        .commands
        .into_iter()
        .find_map(|cmd| match cmd {
            egui::OutputCommand::CopyText(s) => Some(s),
            _ => None,
        })
        .context("未收到节点复制命令")?;
    a.activate(1)?;
    tick(&ctx, &mut a, vec![Input::Paste(data)]);
    assert_eq!(subgraphs(&a.doc).len(), 1);
    assert_ne!(subgraphs(&a.doc)[0]["id"], subgraphs(&original)[0]["id"]);
    let pasted = a.doc.clone();
    a.history(false);
    assert!(a.doc == blank);
    a.history(true);
    assert!(a.doc == pasted);
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("copied.json");
    a.write_document(&path)?;
    assert!(load(&path)? == pasted);
    a.activate(2)?;
    assert!(a.doc == original);
    Ok(())
}

/// 原版 Edge 以 100% / 150% 显示比例在同一示例上得到的世界坐标。
/// 点击和拖动走真实 RawInput；不能直接调用坐标函数来替代命中、捕获或滚轮。
#[test]
fn minimap_navigation_matches_browser() -> Result<()> {
    let ctx = Context::default();
    let mut a = App::new(
        parse(include_str!("../examples/minimap.json"))?,
        None,
        String::new(),
    );
    a.minimap.visible = true;
    a.canvas.fit = false;
    a.canvas.selected = vec![2];
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    let panel = a.minimap.last_panel.unwrap();
    let pos = |x, y| panel.min + vec2(x, y);
    let expect = |a: &App, x, y, z: f32| {
        let center = a.canvas.world(a.canvas.center);
        println!("minimap center={center:?} zoom={:.3}", a.canvas.zoom);
        assert!(center.distance(pos2(x, y)) < 0.01 && (a.canvas.zoom - z).abs() < 0.0001);
        assert_eq!(a.doc, a.saved);
        assert_eq!(a.canvas.selected, [2]);
        assert!(a.undo.is_empty() && a.widget.is_none() && a.search.is_none());
    };
    let origin = pos(125., 100.);
    gesture(&ctx, &mut a, origin, origin);
    expect(&a, 1000., 400., 1.);
    gesture(&ctx, &mut a, origin, pos(170., 82.));
    expect(&a, 1800., 80., 1.);
    let wheel = |a: &mut App, y| {
        tick(
            &ctx,
            a,
            vec![
                Input::PointerMoved(pos(35., 127.)),
                Input::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: vec2(0., y),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        // 快速离开时滚轮惯性仍存在，主画布不能二次缩放。
        tick(&ctx, a, vec![Input::PointerMoved(pos2(580., 300.))]);
        for _ in 0..20 {
            tick(&ctx, a, vec![]);
        }
    };
    wheel(&mut a, 1.);
    expect(&a, -600., 880., 1.1);
    wheel(&mut a, -1.);
    expect(&a, -600., 880., 0.99);
    gesture(&ctx, &mut a, origin, pos(260., 100.));
    expect(&a, 3400., 400., 0.99);
    // 拖过节点和主画布空白，同样不能修改文档或清空选区。
    gesture(&ctx, &mut a, origin, pos(-100., 100.));
    expect(&a, -3000., 400., 0.99);
    let close = pos(236., 12.);
    gesture(&ctx, &mut a, close, close);
    assert!(!a.minimap.visible);
    expect(&a, -3000., 400., 0.99);
    find_shortcut(&ctx, &mut a, Key::M, Modifiers::ALT | Modifiers::SHIFT);
    assert!(a.minimap.visible);
    Ok(())
}

#[test]
fn minimap_cover_prevents_node_drag_and_rebuilds_after_undo() {
    let (ctx, mut a) = setup();
    a.minimap.visible = true;
    for _ in 0..2 {
        tick(&ctx, &mut a, vec![]);
    }
    let panel = a.minimap.last_panel.unwrap();
    a.canvas.fit = false;
    a.canvas.zoom = 1.;
    // 故意将一个节点标题置于小地图点击区正下方。
    a.canvas.offset = panel.center() - pos2(90., -15.);
    tick(&ctx, &mut a, vec![]);
    let pan = |a: &mut App| {
        gesture(&ctx, a, panel.center(), panel.center() + vec2(18., 9.));
        a.canvas.world(a.canvas.center)
    };
    let original = pan(&mut a);
    assert!(a.undo.is_empty() && a.canvas.selected.is_empty());
    assert_eq!(a.doc, a.saved);
    a.checkpoint();
    a.doc["nodes"][5]["pos"][0] = json!(2941);
    tick(&ctx, &mut a, vec![]);
    assert!((pan(&mut a).x - original.x) > 900.);
    a.history(false);
    tick(&ctx, &mut a, vec![]);
    assert!(pan(&mut a).distance(original) < 0.01);
    assert_eq!(a.doc, a.saved);
}

/// 切换作用域或整个标签必须使用当前文档布局；显示选项可共享，视口不可串页。
#[test]
fn minimap_preferences_and_scope_isolation() -> Result<()> {
    let (ctx, mut a) = setup();
    a.minimap.visible = true;
    let settle = |a: &mut App| {
        for _ in 0..3 {
            tick(&ctx, a, vec![]);
        }
    };
    settle(&mut a);
    let camera = (a.canvas.zoom, a.canvas.offset);
    let panel = a.minimap.last_panel.unwrap();
    let toggle = panel.min + vec2(12., 12.);
    gesture(&ctx, &mut a, toggle, toggle);
    settle(&mut a);
    let pos = a.minimap.link_toggle.unwrap().center();
    gesture(&ctx, &mut a, pos, pos);
    assert!(!a.minimap.shows_links());
    gesture(&ctx, &mut a, toggle, toggle);
    assert_eq!(camera, (a.canvas.zoom, a.canvas.offset));
    assert!(a.minimap.link_toggle.is_none());
    assert_eq!(a.doc, a.saved);
    a.add_document(parse(include_str!("../examples/subgraph.json"))?, None);
    a.navigate(Some(0));
    settle(&mut a);
    let pos = a.minimap.last_panel.unwrap().center();
    gesture(&ctx, &mut a, pos, pos);
    let graph = a.g();
    let bounds = list(&graph["nodes"])
        .iter()
        .map(|n| {
            let [x, y] = pair(&n["pos"]);
            let [w, h] = pair(&n["size"]);
            Rect::from_min_size(pos2(x, y), vec2(w, h))
        })
        .reduce(Rect::union)
        .unwrap();
    assert!(a.canvas.world(a.canvas.center).distance(bounds.center()) < 0.01);
    assert!(a.minimap.visible && !a.minimap.shows_links() && a.undo.is_empty());
    assert_eq!(a.doc, a.saved);
    a.activate(0)?;
    settle(&mut a);
    assert_eq!(camera, (a.canvas.zoom, a.canvas.offset));
    assert!(a.minimap.visible && !a.minimap.shows_links() && a.undo.is_empty());
    Ok(())
}

/// 同步 scripts/compat/floating_occlusion.py。手柄外缘、圆心重叠区和遮挡
/// 边缘分别取样，使用独立的原版坐标，不能从待测函数反推点击位置。
#[test]
fn occlusion_floating_gesture_matrix() -> Result<()> {
    let mut count = 0;
    for z in [1., 0.55, 2.25] {
        for reverse in [false, true] {
            let (x, y, sign, dst, mark) = if reverse {
                (425., 250., -1., [222., 232.], 2)
            } else {
                (440., 24., 1., [628., 155.], 1)
            };
            for (cover, dx, expected) in [
                (None, 16.65, "wire"),
                (None, 8., "point"),
                (None, 24., "wire"),
                (None, 32., "other"),
                (Some(-20.), 16.65, "note"),
                (Some(14.), 16.65, "note"),
                (Some(22.), 16.65, "wire"),
            ] {
                let mut doc = parse(include_str!("../examples/floating.json"))?;
                if let Some(c) = cover {
                    let left = if reverse { x - c - 145. } else { x + c };
                    let mut note = crate::notes::create("Note", [left, y + 15.]);
                    note["size"] = json!([145, 80]);
                    insert(&mut doc, note)?;
                }
                let ctx = Context::default();
                let mut app = App::new(doc.clone(), None, String::new());
                for _ in 0..3 {
                    tick(&ctx, &mut app, vec![]);
                }
                app.canvas.zoom = z;
                app.canvas.offset = vec2(668. - x * z, 400. - y * z);
                let start = point(&app, x + dx * sign, y);
                let end = point(&app, dst[0], dst[1]);
                tick(&ctx, &mut app, vec![Input::PointerMoved(start)]);
                gesture(&ctx, &mut app, start, end);
                let now = app.g();
                let actual = if list(&now["floatingLinks"]).len() == 1 {
                    "wire"
                } else if now["nodes"][6]["pos"] != doc["nodes"][6]["pos"] {
                    "note"
                } else if now["extra"]["reroutes"][mark]["pos"]
                    != doc["extra"]["reroutes"][mark]["pos"]
                {
                    "point"
                } else {
                    "other"
                };
                assert_eq!(
                    actual, expected,
                    "z={z} reverse={reverse} cover={cover:?} dx={dx}"
                );
                verify_links(now)?;
                crate::routes::Routes::read(now)?;
                if actual != "other" {
                    app.history(false);
                }
                assert_eq!(app.doc, doc);
                count += 1;
            }
        }
    }
    println!("rust_occlusion cases={count} zooms=3 directions=2 actions=match undo=match");
    Ok(())
}

#[test]
fn occlusion_hidden_socket_drag_and_drop() -> Result<()> {
    for (x, y, tx, ty) in [(222., 232., 628., 177.), (628., 177., 222., 232.)] {
        let mut doc = parse(include_str!("../examples/floating.json"))?;
        // 把普通端口置于最上层便签标题下。拖出时移动便签，拖入时不能
        // 穿过便签连接后方的端口，也不能弹出空白处搜索。
        let i = insert(&mut doc, crate::notes::create("Note", [x - 55., y + 15.]))?;
        let ctx = Context::default();
        let mut a = App::new(doc.clone(), None, String::new());
        for _ in 0..3 {
            tick(&ctx, &mut a, vec![]);
        }
        let from = point(&a, x, y);
        let to = point(&a, tx, ty);
        gesture(&ctx, &mut a, to, from);
        assert!(a.doc == doc && a.undo.is_empty());
        gesture(&ctx, &mut a, from, to);
        assert_ne!(a.g()["nodes"][i]["pos"], doc["nodes"][i]["pos"]);
        assert_eq!(a.g()["links"], doc["links"]);
        a.history(false);
        assert_eq!(a.doc, doc);
    }
    Ok(())
}

/// 第一层只盖住左侧手柄，第二层是折叠标题。新线头应越过两者，既不
/// 挪动原末点，也不按第二层展开前的大高度把新点推到视口外。
#[test]
fn occlusion_fanout_clears_handles_and_keeps_original() -> Result<()> {
    use crate::routes::Routes;
    let mut app = fanout_instance()?;
    let mut first = crate::notes::create("Note", [247., 130.]);
    first["size"] = json!([105, 42]);
    insert(&mut app.doc, first)?;
    let mut second = crate::notes::create("Note", [305., 220.]);
    second["flags"]["collapsed"] = json!(true);
    second["size"] = json!([200, 1600]);
    insert(&mut app.doc, second)?;
    let before = app.doc.clone();
    app.action(Action::Unpack)?;
    let expanded = app.doc.clone();
    let routes = Routes::read(&expanded)?;
    let tips = routes
        .floating
        .iter()
        .map(|f| {
            let p = routes
                .points
                .iter()
                .find(|p| p["id"] == f.link["parentId"])
                .unwrap();
            pair(&p["pos"])
        })
        .collect::<Vec<_>>();
    assert_eq!(tips, [[363., 77.], [363., 237.]]);
    let ctx = Context::default();
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    for ([x, y], dy) in tips.into_iter().zip([15., 232.]) {
        let start = point(&app, x - 16.65, y);
        let dest = point(&app, 222., dy);
        gesture(&ctx, &mut app, start, dest);
    }
    verify_links(app.g())?;
    assert!(Routes::read(app.g())?.floating.is_empty());
    app.history(false);
    app.history(false);
    assert_eq!(app.doc, expanded);
    app.history(false);
    assert_eq!(app.doc, before);
    println!("occlusion_fanout positions=77,237 reconnect=2 undo=match");
    Ok(())
}

#[test]
fn occlusion_fanout_unplaceable_keeps_document() -> Result<()> {
    let mut app = fanout_instance()?;
    let mut giant = crate::notes::create("Note", [300., 132.]);
    giant["size"] = json!([140, 100_000_000]);
    insert(&mut app.doc, giant)?;
    let before = app.doc.clone();
    let history = (app.undo.len(), app.redo.len());
    let failure = app.action(Action::Unpack).unwrap_err();
    assert!(failure.to_string().contains("线头位置"), "{failure}");
    assert_eq!(app.doc, before);
    assert_eq!(history, (app.undo.len(), app.redo.len()));
    Ok(())
}

#[path = "ui_tests/legacy.rs"]
mod legacy_tests;
#[path = "ui_tests/reroute.rs"]
mod reroute;

/// 隔离服务中创建两个独立窗口。第一个窗口的确认应只移除它的两项等待
/// 并打断自己的执行项，第二个窗口的任务必须照常开始并交付预览。
#[test]
#[ignore = "仅限装有 better_queue_fixture 的隔离测试服务"]
fn batch_cancel_two_windows() -> Result<()> {
    let base = media_server();
    assert_eq!(base, "http://127.0.0.1:18189");
    let catalog = backend::catalog(&base)?;
    let mut doc = json!({"version":0.4,"nodes":[],"links":[]});
    for (class, pos) in [
        ("BetterTestQueueMarker", [0., 0.]),
        ("PreviewAny", [440., 0.]),
    ] {
        ensure!(catalog[class].is_object(), "需要隔离等待节点");
        insert(&mut doc, prompt::create(class, &catalog[class], pos))?;
    }
    connect(&mut doc, (0, 0), (1, 0))?;
    let mut cpu = crate::native::Cpu::new();
    // tick 只测试命中，主动丢弃纹理增量。离屏截图必须独立创建图集，
    // 否则第一帧的字体和白色纹素从未送达软件光栅器，会导出纯黑图。
    let ctx = crate::native::Cpu::new().ctx;
    let mut a = App::new(doc.clone(), None, base.clone());
    let mut b = App::new(doc, None, base.clone());
    ensure!(
        a.jobs.test_queue(&ctx, &base)?.is_empty(),
        "请使用空闲的隔离队列"
    );
    a.jobs.close();
    let submit = |app: &mut App, marker: &str, ms: u64, count: usize| -> Result<()> {
        app.doc["nodes"][0]["widgets_values"] = json!([marker, ms]);
        app.repeats = count;
        app.enqueue(false);
        while app.busy {
            let e = app.rx.recv_timeout(Duration::from_secs(20))?;
            app.event(&ctx, e);
        }
        Ok(())
    };
    submit(&mut a, "本窗口 · 运行", 8000, 1)?;
    submit(&mut b, "保留其他窗口", 200, 1)?;
    submit(&mut a, "本窗口 · 等待", 250, 2)?;
    let ids = [1, 2, 3].map(|i| a.runs[&i].clone());
    let rows = a.jobs.test_queue(&ctx, &base)?;
    assert_eq!(
        rows,
        [&ids[0], &b.runs[&1], &ids[1], &ids[2]].map(String::clone)
    );
    let click = |app: &mut App, label: &str| {
        for _ in 0..3 {
            tick(&ctx, app, vec![]);
        }
        let p = text_control(&ctx, app, label, 1000.);
        gesture(&ctx, app, p, p);
    };
    click(&mut a, "只选等待");
    click(&mut a, "取消所选 2 项");
    click(&mut a, "返回选择");
    click(&mut a, "全选本页");
    click(&mut a, "取消所选 3 项");
    a.canvas.fit = true;
    #[cfg(all(windows, feature = "metrics"))]
    let mut meter = crate::metrics::Meter::new()?;
    // 对确认页逐次做 CPU 合成并读取当前测试进程的显存。离屏采样
    // 不涵盖窗口提交。短等待节点最多 8 秒，不能在此等待长回放。
    for _ in 0..8 {
        cpu.snapshot(&mut a, None)?;
        #[cfg(all(windows, feature = "metrics"))]
        meter.sample()?;
    }
    #[cfg(all(windows, feature = "metrics"))]
    meter.report()?;
    if let Some(file) = std::env::var_os("BETTER_CUI_BATCH_SNAPSHOT") {
        let path = std::path::Path::new(&file);
        ensure!(!path.exists(), "请指定新的测试截图路径");
        cpu.snapshot(&mut a, Some(path))?;
        let pixels = image::open(path)?.into_rgb8();
        ensure!(
            pixels
                .pixels()
                .filter(|pixel| pixel[0] > 150)
                .take(1000)
                .count()
                == 1000,
            "确认页未绘制有效文本"
        );
    }
    click(&mut a, "确认取消");
    let deadline = std::time::Instant::now() + Duration::from_secs(22);
    while a.working() || b.working() {
        tick(&ctx, &mut a, vec![]);
        b.drain_events(&ctx);
        ensure!(
            std::time::Instant::now() < deadline,
            "取消后仍有未结束的任务"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(
        a.test_run_starts.iter().map(|x| x.1).collect::<Vec<_>>(),
        [1]
    );
    assert_eq!(b.gallery.text["2"], "保留其他窗口");
    assert_eq!(a.serial, 3);
    assert_eq!(b.serial, 1);
    assert!(a.jobs.test_queue(&ctx, &base)?.is_empty());
    let history = backend::get(&backend::http(), &format!("{base}/history/{}", ids[0]))?;
    assert_eq!(history[&ids[0]]["status"]["status_str"], "error");
    assert!(!backend::cancel_batch(&base, &ids)?);
    println!(
        "batch_cancel windows=2 submitted=4 selected=3 interrupted=1 dequeued=2 other_output=match repeated=no_op"
    );
    Ok(())
}
