//! 对照 scripts/compat/release_reference.py 的鼠标位置、修饰键时序和图变化。
//! 常规测试用合成目录。显式回放另从临时目录读取本轮原版的操作表及 object_info。
use super::tests::{gesture, text_control, tick};
use super::*;
use crate::canvas::release::{Behavior, Options};
use egui::{Context, Event as Input, Modifiers, PointerButton, pos2};
use std::fs;

mod order;

// 最后一项为弹窗动作或预期终态。None 表示没有触发空白松线，区别于设置里的“不执行”。
type Case<'a> = (&'a str, &'a str, bool, Option<Behavior>, &'a str);

fn press(ctx: &Context, app: &mut App, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        let mut events = vec![Input::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }];
        if pressed {
            events.insert(0, Input::ModifiersChanged(modifiers));
        } else {
            events.push(Input::ModifiersChanged(Modifiers::NONE));
        }
        tick(ctx, app, events);
    }
}

pub(super) fn escape(ctx: &Context, app: &mut App) {
    press(ctx, app, Key::Escape, Modifiers::NONE);
}

fn settle(ctx: &Context, app: &mut App) {
    for _ in 0..3 {
        tick(ctx, app, vec![]);
    }
}

fn release(ctx: &Context, app: &mut App, start: &str, end: &str, shift: bool) {
    // 梯度图在原版的画布坐标，包含 35 单位断开圆的内部和恰好位于圆周的落点。
    let point = |name| match name {
        "out" => pos2(221., 14.),
        "widget" => pos2(10., 36.),
        "move" => pos2(630., 154.),
        "dest" => pos2(951., 154.),
        "blank" => pos2(495., -80.),
        "near" => pos2(605., 154.),
        "edge" => pos2(595., 154.),
        _ => panic!("未知松线坐标 {name}"),
    } + app.canvas.offset;
    let (from, to) = (point(start), point(end));
    let button = |pos, pressed, modifiers| Input::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    };
    tick(
        ctx,
        app,
        vec![
            Input::PointerMoved(from),
            button(from, true, Modifiers::NONE),
        ],
    );
    for i in 1..=12 {
        tick(
            ctx,
            app,
            vec![Input::PointerMoved(from.lerp(to, i as f32 / 12.))],
        );
    }
    assert!(app.canvas.dragging());
    // 到达目标后才按 Shift。若在起拖前按下，已接线输出将进入整组移线分支。
    let mods = if shift {
        Modifiers::SHIFT
    } else {
        Modifiers::NONE
    };
    tick(ctx, app, vec![Input::ModifiersChanged(mods)]);
    // 模拟同一批原生事件里先松鼠标再松 Shift。帧末修饰键已清空，分流须读释放事件。
    tick(
        ctx,
        app,
        vec![
            button(to, false, mods),
            Input::ModifiersChanged(Modifiers::NONE),
        ],
    );
    settle(ctx, app);
    assert!(!app.canvas.dragging());
}

fn menu(ctx: &Context, app: &mut App, start: &str, step: &str) {
    // 用实际绘制的控件文字定位并核对次序，不根据候选类型直接调用插入命令。
    let labels = if start == "widget" {
        [
            "width | INT",
            "添加节点",
            "添加分线点",
            "搜索",
            "Reroute",
            "GetImageSize",
            "GetLatentSize",
            "TrainLoraNode",
            "GetAudioLatentSize",
        ]
    } else {
        [
            "IMAGE | IMAGE",
            "添加节点",
            "添加分线点",
            "搜索",
            "Reroute",
            "VAEEncode",
            "VAEEncodeForInpaint",
            "SaveImage",
            "PreviewImage",
        ]
    };
    let positions = labels.map(|label| text_control(ctx, app, label, 300.));
    assert!(
        positions.windows(2).all(|pair| pair[0].y < pair[1].y),
        "{positions:?}"
    );
    if matches!(step, "outside" | "esc") {
        if step == "esc" {
            escape(ctx, app);
            // 原版先放弃连接，仍须点击外部关闭菜单。此时不得误删原线。
            assert!(app.search.is_some());
        }
        let outside = pos2(1030., 601.);
        gesture(ctx, app, outside, outside);
        return;
    }
    let index = match step {
        "Add Node" => 1,
        "Add Reroute" => 2,
        "Search" => 3,
        "Reroute" => 4,
        "PreviewImage" => 8,
        _ => panic!("未知菜单操作 {step}"),
    };
    gesture(ctx, app, positions[index], positions[index]);
    settle(ctx, app);
    if step == "Add Node" {
        text_control(ctx, app, "按分类添加", 0.);
        let outside = pos2(1200., 700.);
        gesture(ctx, app, outside, outside);
    }
}

/// 同时检查历史记录。移动端点并建节点只允许占用一个撤销点。
fn replay(catalog: &mut V, case: Case<'_>, override_setting: bool) -> Result<V> {
    let (start, end, shift, action, step) = case;
    let ctx = Context::default();
    let mut app = App::new(parse(crate::SAMPLE)?, None, String::new());
    // 隔离目录可能很大。同一轮顺序复用，只读引用，不请求用户服务。
    app.catalog = catalog.take();
    app.canvas.fit = false;
    app.canvas.zoom = 1.;
    app.canvas.offset = vec2(145., 180.);
    if override_setting {
        let requested = action.unwrap();
        let options = if shift {
            Options {
                shift: requested,
                ..Options::default()
            }
        } else {
            Options {
                plain: requested,
                ..Options::default()
            }
        };
        options.set(&ctx);
    }
    settle(&ctx, &mut app);
    let before = app.doc.clone();
    release(&ctx, &mut app, start, end, shift);
    if matches!(action, Some(Behavior::Search | Behavior::Menu)) {
        assert!(app.search.is_some(), "{case:?}");
        assert_eq!(app.doc, before, "弹窗确认前改变了文档 {case:?}");
        assert!(app.undo.is_empty());
    }
    if action == Some(Behavior::Menu) {
        menu(&ctx, &mut app, start, step);
    }
    if action == Some(Behavior::Search) || step == "Search" {
        assert!(
            app.search.is_some() && ctx.egui_wants_keyboard_input(),
            "{case:?}"
        );
        text_control(&ctx, &mut app, "搜索节点、别名、分类或端口名称", 0.);
        escape(&ctx, &mut app);
    }
    settle(&ctx, &mut app);
    assert!(app.search.is_none(), "{case:?}");
    verify_links(app.g())?;
    let created = matches!(step, "Reroute" | "PreviewImage");
    let moved = start == "move" && (action != Some(Behavior::Menu) || step == "outside" || created);
    let mut expected = before["links"].clone();
    let edges = expected.as_array_mut().unwrap();
    if moved {
        edges.retain(|edge| edge[0] != 2);
    }
    if end == "dest" {
        edges.retain(|edge| edge[0] != 5);
    }
    if created || end == "dest" {
        let node = if created { 7 } else { 6 };
        edges.push(json!([6, 1, 0, node, 0, "IMAGE"]));
    }
    assert_eq!(app.g()["links"], expected, "{case:?}");
    assert_eq!(
        list(&app.g()["nodes"]).len(),
        6 + usize::from(created),
        "{case:?}"
    );
    if created {
        let item = &app.g()["nodes"][6];
        assert_eq!(item["type"], step);
        assert_eq!(pair(&item["pos"]), [495., -80.]);
    }
    let parked = step == "Add Reroute";
    assert_eq!(list(&app.g()["floatingLinks"]).len(), usize::from(parked));
    if moved || created || parked || end == "dest" {
        let after = app.doc.clone();
        assert_eq!(app.undo.len(), 1, "{case:?}");
        app.history(false);
        assert_eq!(app.doc, before, "{case:?} undo");
        app.history(true);
        assert_eq!(app.doc, after, "{case:?} redo");
    } else {
        assert_eq!(app.doc, before, "{case:?}");
        assert!(app.undo.is_empty());
    }
    *catalog = app.catalog.take();
    Ok(app.doc.take())
}

#[test]
fn release_menu_search_and_cancel() -> Result<()> {
    // 合成目录只需保证输入输出声明和顺序，避免常规测试依赖临时后端。
    let mut catalog = json!({});
    for name in [
        "VAEEncode",
        "VAEEncodeForInpaint",
        "SaveImage",
        "PreviewImage",
    ] {
        catalog[name] = json!({"name":name,"category":"image","input":{"required":{"images":["IMAGE"]}},"output":[]});
    }
    let menu = Some(Behavior::Menu);
    for case in [
        ("out", "blank", true, menu, "Reroute"),
        ("out", "blank", true, menu, "Search"),
        ("move", "near", true, None, "disconnect"),
        ("move", "edge", true, menu, "esc"),
        ("move", "blank", true, menu, "outside"),
        ("move", "blank", true, menu, "PreviewImage"),
        ("move", "blank", false, Some(Behavior::Search), "esc"),
    ] {
        replay(&mut catalog, case, false)?;
    }
    replay(
        &mut catalog,
        ("move", "blank", true, Some(Behavior::None), "disconnect"),
        true,
    )?;
    Ok(())
}

#[test]
fn release_menu_category_insert_and_undo() -> Result<()> {
    // 正向移动旧线、反向从控件拉线都应选中第一个兼容槽。故意把不兼容的
    // MASK 放在第 0 槽，并提供两个同类型端口，防止只按节点类型猜测槽号。
    for (start, link) in [
        ("move", json!([6, 1, 0, 7, 1, "IMAGE"])),
        ("widget", json!([6, 7, 1, 1, 0, "INT"])),
    ] {
        let ctx = Context::default();
        let mut app = App::new(parse(crate::SAMPLE)?, None, String::new());
        app.catalog = json!({
            "CategoryProbe": {
                "name":"CategoryProbe", "display_name":"分类测试节点", "category":"image/filters",
                "input":{"required":{"alpha":["MASK"],"left":["IMAGE"],"right":["IMAGE"]}},
                "input_order":{"required":["alpha","left","right"]},
                "output":["MASK","INT","INT"], "output_name":["mask","width","height"]
            }
        });
        app.canvas.fit = false;
        app.canvas.zoom = 1.;
        app.canvas.offset = vec2(145., 180.);
        // 快捷建议只保留 Reroute，分类列表仍须能找到自定义节点。
        Options {
            count: 1,
            ..Options::default()
        }
        .set(&ctx);
        settle(&ctx, &mut app);
        let before = app.doc.clone();
        release(&ctx, &mut app, start, "blank", true);
        let click = |app: &mut App, label, min_x| {
            let at = text_control(&ctx, app, label, min_x);
            gesture(&ctx, app, at, at);
            settle(&ctx, app);
        };
        click(&mut app, "添加节点", 300.);
        // 只命中右侧分类面板。往返一次也不能提前断开旧线或创建撤销记录。
        let panel = text_control(&ctx, &mut app, "按分类添加", 0.).x - 80.;
        for label in ["图像 / 滤镜", "‹ 返回分类", "图像 / 滤镜"] {
            click(&mut app, label, panel);
            assert!(app.search.is_some());
            assert_eq!(app.doc, before);
            assert!(app.undo.is_empty());
        }
        click(&mut app, "分类测试节点", panel);
        assert!(app.search.is_none(), "{start}");
        verify_links(app.g())?;
        let node = &app.g()["nodes"][6];
        assert_eq!(node["type"], "CategoryProbe");
        assert_eq!(pair(&node["pos"]), [495., -80.]);
        let mut edges = list(&before["links"]).to_vec();
        if start == "move" {
            edges.retain(|edge| edge[0] != 2);
        }
        edges.push(link);
        assert_eq!(list(&app.g()["links"]), edges, "{start}");
        assert_eq!(app.undo.len(), 1);
        let after = app.doc.clone();
        // 通过窗口快捷键确认弹窗已交还键盘焦点，撤销和重做要同时覆盖节点与边。
        press(&ctx, &mut app, Key::Z, Modifiers::COMMAND);
        assert_eq!(app.doc, before, "{start} undo");
        press(&ctx, &mut app, Key::Y, Modifiers::COMMAND);
        assert_eq!(app.doc, after, "{start} redo");
    }
    Ok(())
}

#[test]
#[ignore = "由 scripts/compat/release_reference.py 提供本次原版操作表和目录，重开全部导出结果"]
fn release_browser_export() -> Result<()> {
    let dir = PathBuf::from(std::env::var("BETTER_CUI_RELEASE_DIR")?);
    let bytes = fs::read(dir.join("cases.json"))?;
    let cases: Vec<Case<'_>> = serde_json::from_slice(&bytes)?;
    assert_eq!(cases.len(), 18);
    let mut catalog: V = serde_json::from_slice(&fs::read(dir.join("object_info.json"))?)?;
    for (index, case) in cases.into_iter().enumerate() {
        println!("release {index}: {case:?}");
        let doc = replay(&mut catalog, case, index >= 14)?;
        serde_json::to_writer(
            fs::File::create_new(dir.join(format!("{index}.json")))?,
            &doc,
        )?;
    }
    Ok(())
}
