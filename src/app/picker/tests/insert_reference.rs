//! 按原版浏览器的操作表回放搜索插入。起点通过画布真实端口定位，
//! 落点、选区和连线仅作为断言，不能参与节点创建或导出结果的修正。
use super::*;
use egui::PointerButton;
use std::fs;

#[derive(serde::Deserialize)]
struct Case {
    input: V,
    start: String,
    origin: Option<[usize; 2]>,
    zoom: f32,
    offset: [f32; 2],
    at: [f32; 2],
    pointer: Option<[f32; 2]>,
    query: String,
    follow: bool,
    entered: [f32; 2],
    entered_selected: Vec<usize>,
    entered_links: V,
    action: String,
    confirm: [f32; 2],
    moved: [f32; 2],
    id: Option<usize>,
    class: String,
    pos: Option<[f32; 2]>,
    links: V,
    selected: Vec<usize>,
}

fn settle(ctx: &Context, app: &mut App) {
    for _ in 0..3 {
        tick(ctx, app, vec![]);
    }
}

/// 多条下游一起换源时，按下鼠标前按 Shift，松开鼠标前放开 Shift。
/// 这两处修饰键分别影响拖动方向与松线弹窗，不能合成同一帧。
fn open(ctx: &Context, app: &mut App, case: &Case) -> Result<()> {
    let to = Pos2::from(case.at) * case.zoom + app.canvas.offset;
    let Some([id, slot]) = case.origin else {
        assert_eq!(case.start, "blank");
        tick(ctx, app, vec![Input::PointerMoved(to)]);
        gesture(ctx, app, to, to);
        gesture(ctx, app, to, to);
        return Ok(());
    };
    let out = match case.start.as_str() {
        "out" | "multi" => true,
        "move" | "widget" => false,
        other => panic!("未知搜索起点 {other}"),
    };
    let index = list(&app.g()["nodes"])
        .iter()
        .position(|n| n["id"] == id)
        .context("原版起拖节点不存在")?;
    let port = Geometry::new(app.g(), &app.catalog, &[])
        .socket_position(index, out, slot)
        .context("起拖端口没有画布坐标")?;
    let from = port * case.zoom + app.canvas.offset;
    let button = |pos, pressed, modifiers| Input::PointerButton {
        pos,
        pressed,
        modifiers,
        button: PointerButton::Primary,
    };
    let mods = if case.start == "multi" {
        Modifiers::SHIFT
    } else {
        Modifiers::NONE
    };
    tick(
        ctx,
        app,
        vec![Input::PointerMoved(from), Input::ModifiersChanged(mods)],
    );
    tick(ctx, app, vec![button(from, true, mods)]);
    for i in 1..=10 {
        tick(
            ctx,
            app,
            vec![Input::PointerMoved(from.lerp(to, i as f32 / 10.))],
        );
    }
    assert!(app.canvas.dragging());
    tick(ctx, app, vec![Input::ModifiersChanged(Modifiers::NONE)]);
    tick(ctx, app, vec![button(to, false, Modifiers::NONE)]);
    Ok(())
}

fn press(ctx: &Context, app: &mut App, key: Key, modifiers: Modifiers) {
    let event = |pressed| Input::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    tick(
        ctx,
        app,
        vec![Input::ModifiersChanged(modifiers), event(true)],
    );
    tick(
        ctx,
        app,
        vec![event(false), Input::ModifiersChanged(Modifiers::NONE)],
    );
}

/// 从原版导出的屏幕点移动指针后再确认或取消。各帧都由 App 分发，
/// 否则会漏测右键穿透到画布菜单、左键误选底下节点等问题。
fn finish(ctx: &Context, app: &mut App, case: &Case, before: &V) -> Result<()> {
    assert_eq!(app.placing_search(), case.follow);
    let at = Pos2::from(case.confirm);
    tick(ctx, app, vec![Input::PointerMoved(at)]);
    settle(ctx, app);
    assert_eq!(app.placing_search(), case.follow);
    verify_frame(app, case, before, Some(case.moved))?;
    assert_eq!(case.follow, case.action != "none");
    match case.action.as_str() {
        "none" => {}
        "click" => gesture(ctx, app, at, at),
        "right" => {
            for pressed in [true, false] {
                tick(
                    ctx,
                    app,
                    vec![Input::PointerButton {
                        pos: at,
                        button: PointerButton::Secondary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    }],
                );
            }
        }
        "Escape" => press(ctx, app, Key::Escape, Modifiers::NONE),
        "Delete" => press(ctx, app, Key::Delete, Modifiers::NONE),
        "Backspace" => press(ctx, app, Key::Backspace, Modifiers::NONE),
        other => panic!("未知搜索落点操作 {other}"),
    }
    // 原版回放在结束操作后继续移出，防止只检查点击瞬间而漏掉仍跟随的节点。
    tick(ctx, app, vec![Input::PointerMoved(pos2(1092., 738.))]);
    settle(ctx, app);
    assert!(!app.placing_search() && app.search.is_none());
    assert!(!egui::Popup::is_any_open(ctx), "结束放置后不应弹出画布菜单");
    Ok(())
}

/// pending 为回车或移动后的节点位置，None 表示操作已经结束（包括取消）。
/// 移动阶段继续检查回车时的选区和边表，不能每帧重新分配边号。
/// 用工作流 ID 比较，避免数组下标恰好与节点编号相邻导致假阳性。
fn verify_frame(app: &App, case: &Case, before: &V, pending: Option<[f32; 2]>) -> Result<()> {
    verify_links(app.g())?;
    let (id, pos, links, ids) = if pending.is_some() {
        // 关闭跟随时节点已落下但没有选区；取消时最终 ID 为空，
        // 此时须通过原版在 Enter 后的选区识别被撤回的节点。
        let id = case
            .id
            .or_else(|| case.entered_selected.first().copied())
            .context("原版没有记录插入节点的编号")?;
        (
            Some(id),
            pending,
            &case.entered_links,
            &case.entered_selected,
        )
    } else {
        (case.id, case.pos, &case.links, &case.selected)
    };
    let nodes = list(&app.g()["nodes"]);
    assert_eq!(
        nodes.len(),
        list(&before["nodes"]).len() + usize::from(id.is_some()),
        "{}",
        app.status
    );
    assert_eq!(id.is_some(), pos.is_some());
    if let (Some(id), Some(expected)) = (id, pos) {
        let node = nodes
            .iter()
            .find(|n| n["id"] == id)
            .context("新节点编号与原版不一致")?;
        assert_eq!(node["type"], case.class);
        let actual: [f32; 2] = serde_json::from_value(node["pos"].clone())?;
        // 三种倍率的屏幕取点均可精确还原整数坐标，与浏览器脚本逐值比较。
        assert_eq!(actual, expected);
        assert_eq!(pair(&node["size"])[0], 140., "原版两个纯端口节点的宽度");
    }
    let selected: Vec<_> = app
        .canvas
        .selected
        .iter()
        .map(|&i| &nodes[i]["id"])
        .collect();
    assert_eq!(json!(selected), json!(ids));
    assert_eq!(&app.g()["links"], links, "逐边核对编号、方向和槽号");
    Ok(())
}

fn replay(catalog: &mut V, mut case: Case) -> Result<V> {
    let ctx = Context::default();
    // 默认开启的用例故意不设值，防止配置缺项时错误地走到立即放置分支。
    if !case.follow {
        crate::app::picker::set_follow(&ctx, false);
    }
    verify_links(&case.input)?;
    let mut app = App::new(case.input.take(), None, String::new());
    app.catalog = catalog.take();
    app.canvas.fit = false;
    app.canvas.zoom = case.zoom;
    app.canvas.offset = case.offset.into();
    settle(&ctx, &mut app);
    let before = app.doc.clone();
    open(&ctx, &mut app, &case)?;
    settle(&ctx, &mut app);
    assert!(app.search.is_some() && ctx.egui_wants_keyboard_input());
    assert_eq!(app.canvas.pending_link.is_some(), case.origin.is_some());
    tick(&ctx, &mut app, vec![Input::Text(case.query.clone())]);
    settle(&ctx, &mut app);
    // pointer 是输入后、按 Enter 前移动到的屏幕坐标，不是世界坐标。
    if let Some(point) = case.pointer {
        tick(&ctx, &mut app, vec![Input::PointerMoved(point.into())]);
        settle(&ctx, &mut app);
    }
    let picker = app.search.as_ref().context("键入后搜索框已关闭")?;
    assert_eq!(picker.query, case.query);
    assert_eq!(app.doc, before, "回车确认前不应先断线或写入节点");
    assert!(app.undo.is_empty());
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    settle(&ctx, &mut app);
    assert!(app.search.is_none() && app.canvas.pending_link.is_none());
    assert!(!ctx.egui_wants_keyboard_input());
    verify_frame(&app, &case, &before, Some(case.entered))?;
    finish(&ctx, &mut app, &case, &before)?;
    verify_frame(&app, &case, &before, None)?;
    // 取消新线不改变图。移动旧线后取消仍会断开原线，这一次断线也须可撤销。
    let edited = case.id.is_some() || case.links != before["links"];
    assert_eq!(app.undo.len(), usize::from(edited));
    if !edited {
        assert_eq!(app.doc, before);
    }
    let after = app.doc.clone();
    // 由窗口快捷键确认搜索框已交还焦点。导出重做后的实际文档供原版重开。
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    press(&ctx, &mut app, Key::Z, ctrl);
    assert_eq!(app.doc, before, "撤销应恢复整份初始工作流");
    press(&ctx, &mut app, Key::Y, ctrl);
    assert_eq!(app.doc, after, "重做应恢复插入位置及所有连线");
    *catalog = app.catalog.take();
    Ok(app.doc.take())
}

#[test]
#[ignore = "由 scripts/compat/search_insert_reference.py 提供原版操作表、目录并重开导出结果"]
fn search_insert_reference() -> Result<()> {
    let dir = PathBuf::from(std::env::var("BETTER_CUI_SEARCH_INSERT_DIR")?);
    let cases: Vec<Case> = serde_json::from_slice(&fs::read(dir.join("cases.json"))?)?;
    let mut catalog: V = serde_json::from_slice(&fs::read(dir.join("object_info.json"))?)?;
    ensure!(catalog.is_object(), "缺少节点目录");
    assert_eq!(cases.len(), 28, "缺少原版操作，不能只比较已成功的部分");
    for (index, case) in cases.into_iter().enumerate() {
        println!(
            "insert {index} {} zoom={} pointer={:?} query={} follow={} action={}",
            case.start, case.zoom, case.pointer, case.query, case.follow, case.action
        );
        let doc = replay(&mut catalog, case)?;
        serde_json::to_writer(
            fs::File::create_new(dir.join(format!("{index}.json")))?,
            &doc,
        )?;
    }
    Ok(())
}
