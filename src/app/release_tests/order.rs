//! 用与 1.58.5 浏览器共用的按键时序操作真实窗口 UI。这里不调用插入、
//! 断开、换源或撤销命令。原版实测的边表已在 Python 侧用固定预期逐项核对。
use super::*;

#[derive(Debug, serde::Deserialize)]
struct Order<'a> {
    start: &'a str,
    double: bool,
    first: &'a str,
    last: &'a str,
    action: &'a str,
    change: &'a str,
    end: &'a str,
    early: bool,
    links: V,
}

fn modifiers(keys: &str) -> Modifiers {
    match keys {
        "" => Modifiers::NONE,
        "Shift" => Modifiers::SHIFT,
        "Control+Alt+Shift" => {
            Modifiers::CTRL | Modifiers::COMMAND | Modifiers::ALT | Modifiers::SHIFT
        }
        _ => panic!("未知按键组合 {keys}"),
    }
}

fn drag(ctx: &Context, app: &mut App, case: &Order<'_>, before: &V) {
    // 从相同的渐变示例起拖。near 要先拖到断线圆外，等渲染后再折返。
    let offset = app.canvas.offset;
    let at = |key| match key {
        "out" => pos2(221., 14.),
        "move" => pos2(630., 154.),
        "other" => pos2(221., 231.),
        "dest" => pos2(951., 154.),
        "blank" => pos2(495., -80.),
        "near" => pos2(605., 154.),
        _ => panic!("未知端点 {key}"),
    } + offset;
    let from = at(case.start);
    let to = at(case.end);
    let first = modifiers(case.first);
    let last = modifiers(case.last);
    let button = |pos, pressed, modifiers| Input::PointerButton {
        pos,
        pressed,
        modifiers,
        button: PointerButton::Primary,
    };
    tick(
        ctx,
        app,
        vec![
            Input::PointerMoved(from),
            Input::ModifiersChanged(first),
            button(from, true, first),
        ],
    );
    if case.early {
        tick(ctx, app, vec![Input::ModifiersChanged(Modifiers::NONE)]);
    }
    let mut origin = from;
    if case.end == "near" {
        for i in 1..=10 {
            tick(
                ctx,
                app,
                vec![Input::PointerMoved(from.lerp(at("blank"), i as f32 / 10.))],
            );
        }
        origin = at("blank");
        settle(ctx, app);
    }
    for i in 1..=10 {
        tick(
            ctx,
            app,
            vec![Input::PointerMoved(origin.lerp(to, i as f32 / 10.))],
        );
    }
    settle(ctx, app);
    assert!(app.canvas.dragging());
    assert_eq!(&app.doc, before);
    assert!(app.undo.is_empty());
    tick(ctx, app, vec![Input::ModifiersChanged(last)]);
    tick(
        ctx,
        app,
        vec![
            button(to, false, last),
            Input::ModifiersChanged(Modifiers::NONE),
        ],
    );
    settle(ctx, app);
    assert!(!app.canvas.dragging());
}

fn popup(ctx: &Context, app: &mut App, case: &Order<'_>, before: &V) {
    if case.action == "direct" {
        return;
    }
    let upstream = case.start == "out" && case.first == "Shift";
    let menu = modifiers(case.last).shift;
    let wire = app.canvas.pending_link.expect("弹窗显示期间应保留移动线头");
    assert_eq!(wire.start.want_output(), upstream);
    assert_eq!(&app.doc, before);
    assert!(app.undo.is_empty());
    if menu {
        // 连到两个输入的输出组仍以第一个下游输入的名称和类型生成标题与上游建议。
        let labels = if upstream {
            [
                "destination | IMAGE",
                "添加节点",
                "添加分线点",
                "搜索",
                "Reroute",
                "VAEDecode",
                "SaveImage",
                "PreviewImage",
                "LoadImage",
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
        let points = labels.map(|name| text_control(ctx, app, name, 300.));
        assert!(
            points.windows(2).all(|pair| pair[0].y < pair[1].y),
            "{points:?}"
        );
        if matches!(case.action, "esc" | "outside") {
            if case.action == "esc" {
                escape(ctx, app);
                settle(ctx, app);
                assert!(app.search.is_some() && app.canvas.pending_link.is_none());
                assert_eq!(&app.doc, before);
                assert!(app.undo.is_empty());
                text_control(ctx, app, labels[0], 300.);
            }
            let outside = pos2(1200., 700.);
            gesture(ctx, app, outside, outside);
        } else {
            let label = match case.action {
                "Add Reroute" => "添加分线点",
                "Search" => "搜索",
                name => name,
            };
            let at = points[labels.iter().position(|&s| s == label).unwrap()];
            gesture(ctx, app, at, at);
        }
        settle(ctx, app);
    }
    if !menu || case.action == "Search" {
        assert!(app.canvas.pending_link.is_some() && ctx.egui_wants_keyboard_input());
        assert_eq!(&app.doc, before);
        assert!(app.undo.is_empty());
        text_control(ctx, app, "搜索节点、别名、分类或端口名称", 0.);
        escape(ctx, app);
        settle(ctx, app);
    }
}

fn replay_order(catalog: &mut V, case: &Order<'_>) -> Result<V> {
    let ctx = Context::default();
    let mut doc = parse(crate::SAMPLE)?;
    if case.double {
        // 只改变原 3 号边的来源，保留两条边号，便于判断是否重新分配了编号。
        doc["links"][2][1] = json!(1);
        doc["nodes"][0]["outputs"][0]["links"] = json!([2, 3]);
        doc["nodes"][1]["outputs"][0]["links"] = json!([]);
    }
    verify_links(&doc)?;
    let mut app = App::new(doc, None, String::new());
    app.catalog = catalog.take();
    app.canvas.fit = false;
    app.canvas.zoom = 1.;
    app.canvas.offset = vec2(145., 180.);
    settle(&ctx, &mut app);
    let before = app.doc.clone();
    drag(&ctx, &mut app, case, &before);
    popup(&ctx, &mut app, case, &before);
    assert!(app.search.is_none() && app.canvas.pending_link.is_none());
    assert!(!ctx.egui_wants_keyboard_input());
    verify_links(app.g())?;
    assert_eq!(app.g()["links"], case.links);
    let created = matches!(case.change, "LoadImage" | "PreviewImage" | "Reroute");
    assert_eq!(list(&app.g()["nodes"]).len(), 6 + usize::from(created));
    if created {
        let node = &app.g()["nodes"][6];
        assert_eq!(node["type"], case.change);
        assert_eq!(node["id"], 7);
        assert_eq!(pair(&node["pos"]), [495., -80.]);
    }
    let parked = matches!(case.change, "input" | "output");
    let points = list(&app.g()["extra"]["reroutes"]);
    let wires = list(&app.g()["floatingLinks"]);
    assert_eq!(points.len(), usize::from(parked));
    assert_eq!(wires.len(), usize::from(parked));
    if parked {
        assert_eq!(points[0]["floating"]["slotType"], case.change);
        assert_eq!(points[0]["id"], 1);
        assert_eq!(pair(&points[0]["pos"]), [495., -80.]);
        let wire = &wires[0];
        assert_eq!(wire["id"], 6);
        assert_eq!(wire["parentId"], 1);
        assert_eq!(wire["type"], "IMAGE");
        let ends = json!([
            wire["origin_id"],
            wire["origin_slot"],
            wire["target_id"],
            wire["target_slot"]
        ]);
        assert_eq!(
            ends,
            if case.change == "input" {
                json!([-1, -1, 5, 0])
            } else {
                json!([1, 0, -1, -1])
            }
        );
    }
    if case.change == "keep" {
        assert_eq!(app.doc, before);
        assert!(app.undo.is_empty());
    } else {
        let after = app.doc.clone();
        assert_eq!(app.undo.len(), 1);
        press(&ctx, &mut app, Key::Z, Modifiers::COMMAND);
        assert_eq!(app.doc, before);
        press(&ctx, &mut app, Key::Y, Modifiers::COMMAND);
        assert_eq!(app.doc, after);
    }
    *catalog = app.catalog.take();
    Ok(app.doc.take())
}

#[test]
#[ignore = "由 scripts/compat/release_order_reference.py 提供原版边表并重开全部结果"]
fn release_order_browser_export() -> Result<()> {
    let dir = PathBuf::from(std::env::var("BETTER_CUI_RELEASE_ORDER_DIR")?);
    let bytes = fs::read(dir.join("cases.json"))?;
    let cases: Vec<Order<'_>> = serde_json::from_slice(&bytes)?;
    assert_eq!(cases.len(), 34);
    let mut catalog: V = serde_json::from_slice(&fs::read(dir.join("object_info.json"))?)?;
    for (index, case) in cases.iter().enumerate() {
        println!("release order {index}: {case:?}");
        let doc = replay_order(&mut catalog, case)?;
        serde_json::to_writer(
            fs::File::create_new(dir.join(format!("{index}.json")))?,
            &doc,
        )?;
    }
    Ok(())
}
