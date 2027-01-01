//! 连线外观仅改变主画布。通过真实菜单、鼠标与 CPU 绘制验证设置
//! 和命中测试独立于工作流内容；测试样例截图不接触用户目录。
use super::layout_tests::{context, pick};
use super::tests::{gesture, tick};
use super::*;
use crate::canvas::links::Style;
use crate::route_view::Mode;
use egui::{Context, Event as Input, Modifiers, PointerButton, pos2};

mod drag_order;
mod number_zoom;
mod port_drag;

fn sample(ctx: &Context, doc: V) -> App {
    let mut a = App::new(doc, None, String::new());
    a.canvas.zoom = 1.;
    a.canvas.fit = false;
    a.canvas.offset = vec2(75., 235.);
    for _ in 0..3 {
        tick(ctx, &mut a, vec![]);
    }
    a
}

fn choose(ctx: &Context, a: &mut App, item: &str) {
    // 切换标签会改变画布可用区域，先让布局稳定，并移出上次关闭的浮层。
    let at = pos2(82., 125.);
    tick(ctx, a, vec![Input::PointerMoved(at)]);
    for _ in 0..3 {
        tick(ctx, a, vec![]);
    }
    assert!(!egui::Popup::is_any_open(ctx), "菜单在选择 {item} 前仍开启");
    context(ctx, a, at);
    assert!(egui::Popup::is_any_open(ctx), "未展开菜单 {item}");
    pick(ctx, a, "连线显示", item);
}

#[test]
fn wire_modes_menu_hide_restore_tabs() -> Result<()> {
    let ctx = Context::default();
    let doc = parse(include_str!("../../examples/stacked-reroutes.json"))?;
    let mut a = sample(&ctx, doc.clone());
    assert_eq!(Style::read(&ctx).mode, Mode::Spline);
    choose(&ctx, &mut a, "直角线");
    assert_eq!(Style::read(&ctx).mode, Mode::Straight);
    choose(&ctx, &mut a, "显示画布连线");
    assert!(!Style::read(&ctx).visible);
    // (325,110) 是两个输出共用的圆点。隐藏时移到该位置只能平移画布。
    let p = pos2(325., 110.) + a.canvas.offset;
    let before = a.canvas.offset;
    gesture(&ctx, &mut a, p, p + vec2(40., 15.));
    assert_eq!(a.canvas.offset, before + vec2(40., 15.));
    assert!(a.canvas.points.is_empty() && a.doc == doc && a.undo.is_empty());
    a.add_document(parse(crate::SAMPLE)?, None);
    assert!(!Style::read(&ctx).visible);
    choose(&ctx, &mut a, "显示画布连线");
    let style = Style::read(&ctx);
    assert!(style.visible && style.mode == Mode::Straight);
    a.activate(0)?;
    assert_eq!(a.doc, doc);
    choose(&ctx, &mut a, "斜折线");
    assert_eq!(Style::read(&ctx).mode, Mode::Linear);
    choose(&ctx, &mut a, "曲线");
    assert_eq!(Style::read(&ctx).mode, Mode::Spline);
    assert!(a.undo.is_empty() && a.doc == doc);
    Ok(())
}

fn alt_click(ctx: &Context, a: &mut App, at: Pos2) {
    let pos = at + a.canvas.offset;
    for pressed in [true, false] {
        tick(
            ctx,
            a,
            vec![
                Input::ModifiersChanged(Modifiers::ALT),
                Input::PointerMoved(pos),
                Input::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::ALT,
                },
            ],
        );
    }
    tick(ctx, a, vec![Input::ModifiersChanged(Modifiers::NONE)]);
}

#[test]
fn wire_modes_distinct_targets_and_undo() -> Result<()> {
    // 样例第二条边的端点是 (222,15) 与 (628,155)。折角和斜线上的点
    // 均在空白区域，不在原曲线的六点容差里。隐藏后它们不能再插入分线点。
    for (mode, at) in [
        (Mode::Straight, pos2(425., 40.)),
        (Mode::Linear, pos2(314., 43.67)),
    ] {
        for visible in [true, false] {
            let ctx = Context::default();
            let doc = parse(crate::SAMPLE)?;
            let mut a = sample(&ctx, doc.clone());
            Style { visible, mode }.set(&ctx);
            alt_click(&ctx, &mut a, at);
            assert_eq!(a.undo.len(), usize::from(visible), "{mode:?} {visible}");
            if visible {
                let r = crate::routes::Routes::read(&a.doc)?;
                assert_eq!(r.paths[1].len(), 1);
                assert_eq!(r.points.len(), 1);
                verify_links(&a.doc)?;
                a.history(false);
            }
            assert_eq!(a.doc, doc);
        }
    }
    Ok(())
}

/// 正反方向及同一高度的路径都应完整。重复点不产生 NaN，逆向端口仍有短段。
#[test]
fn wire_modes_reverse_and_zero_length() {
    let a = pos2(100., 30.);
    let b = pos2(-20., -40.);
    assert_eq!(
        Mode::Straight.polyline(a, b, 1., true, true),
        [
            a,
            pos2(110., 30.),
            pos2(40., 30.),
            pos2(40., -40.),
            pos2(-30., -40.),
            b
        ]
    );
    assert_eq!(
        Mode::Linear.polyline(a, b, 2., true, true),
        [a, pos2(130., 30.), pos2(-50., -40.), b]
    );
    assert_eq!(Mode::Straight.polyline(a, a, 1., false, false), [a]);
}

#[test]
fn wire_modes_cpu_frames() -> Result<()> {
    let doc = parse(include_str!("../../examples/stacked-reroutes.json"))?;
    let mut a = App::new(doc.clone(), None, String::new());
    let mut cpu = crate::native::Cpu::new();
    #[cfg(all(windows, feature = "metrics"))]
    let mut meter = crate::metrics::Meter::new()?;
    for (mode, visible, name) in [
        (Mode::Spline, true, "spline"),
        (Mode::Linear, true, "linear"),
        (Mode::Straight, true, "straight"),
        (Mode::Straight, false, "hidden"),
    ] {
        Style { mode, visible }.set(&cpu.ctx);
        let path = std::env::var_os("BETTER_CUI_WIRE_SCREEN")
            .map(|prefix| PathBuf::from(prefix).with_extension(format!("{name}.png")));
        ensure!(path.as_ref().is_none_or(|p| !p.exists()), "截图已存在");
        for i in 0..6 {
            cpu.snapshot(&mut a, if i == 5 { path.as_deref() } else { None })?;
            #[cfg(all(windows, feature = "metrics"))]
            meter.sample()?;
        }
        assert_eq!(a.doc, doc);
    }
    #[cfg(all(windows, feature = "metrics"))]
    meter.report()?;
    println!("wire_modes_cpu samples=24 unchanged=true");
    Ok(())
}

#[test]
fn wire_modes_local_scopes() -> Result<()> {
    let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let (mut files, mut scopes, mut edges) = (0, 0, 0);
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&path)?;
        let mut a = App::new(doc.clone(), None, String::new());
        let ctx = Context::default();
        files += 1;
        for sub in std::iter::once(None).chain((0..subgraphs(&doc).len()).map(Some)) {
            a.navigate(sub);
            for (mode, visible) in [
                (Mode::Linear, true),
                (Mode::Straight, true),
                (Mode::Straight, false),
                (Mode::Spline, true),
            ] {
                Style { mode, visible }.set(&ctx);
                tick(&ctx, &mut a, vec![]);
                ensure!(a.doc == doc && a.undo.is_empty(), "显示切换影响文档");
            }
            scopes += 1;
            edges += list(&a.g()["links"]).len();
        }
    }
    println!("wire_modes_local files={files} scopes={scopes} edges={edges} submitted=0 written=0");
    Ok(())
}

fn labelled_example() -> Result<V> {
    use presentation::Change::*;
    let mut doc = parse(include_str!("../../examples/stacked-reroutes.json"))?;
    for (id, name) in [(2, "Base"), (3, ""), (6, "Branch"), (1, "Keep")] {
        if id != 1 {
            presentation::update(&mut doc, &json!(id), Hide(true))?;
        }
        if !name.is_empty() {
            presentation::update(&mut doc, &json!(id), Rename(name.into()))?;
        }
    }
    Ok(doc)
}

#[test]
fn link_badges_roundtrip_clipboard_and_cpu() -> Result<()> {
    let doc = labelled_example()?;
    let mut cpu = crate::native::Cpu::new();
    let mut a = App::new(parse(&doc.to_string())?, None, String::new());
    let prefix = std::env::var_os("BETTER_CUI_BADGE_PREFIX").map(PathBuf::from);
    let png = prefix.as_ref().map(|p| p.with_extension("png"));
    if let Some(p) = prefix {
        ensure!(!p.with_extension("png").exists(), "截图已存在");
        serde_json::to_writer(std::fs::File::create_new(p.with_extension("json"))?, &doc)?;
    }
    #[cfg(all(windows, feature = "metrics"))]
    let mut meter = crate::metrics::Meter::new()?;
    for i in 0..10 {
        cpu.snapshot(&mut a, if i == 9 { png.as_deref() } else { None })?;
        #[cfg(all(windows, feature = "metrics"))]
        meter.sample()?;
    }
    #[cfg(all(windows, feature = "metrics"))]
    meter.report()?;
    assert_eq!(a.doc, doc);
    // 两条有共同前缀的输入都隐藏后，分线点不应残留；显示任意一条时前缀恢复。
    let mut restored = doc.clone();
    presentation::update(&mut restored, &json!(2), presentation::Change::Hide(false))?;
    assert_eq!(
        restored["extra"]["linkPresentation"]["2"],
        json!({"label":"Base"})
    );
    let all: Vec<_> = (0..list(&doc["nodes"]).len()).collect();
    let f = crate::clipboard::selection(&doc, None, &all)?;
    let (mut pasted, _) = crate::clipboard::paste_document(&doc, None, &f.to_string(), None)?;
    verify_links(&pasted)?;
    let count = list(&doc["links"]).len();
    for i in 0..count {
        let src = &doc["links"][i];
        let dest = &pasted["links"][i + count];
        assert_ne!(slot(src, 0), slot(dest, 0));
        assert_eq!(
            presentation::get(&doc, src),
            presentation::get(&pasted, dest)
        );
    }
    disconnect(&mut pasted, &json!(2));
    assert!(pasted["extra"]["linkPresentation"]["2"].is_null());
    assert_eq!(pasted["extra"]["linkPresentation"]["6"]["label"], "Branch");
    verify_links(&pasted)?;
    println!("link_badges_cpu frames=10 clipboard={count} unchanged=true");
    Ok(())
}

fn click_item(ctx: &Context, a: &mut App, at: Pos2, item: &str) {
    tick(ctx, a, vec![Input::PointerMoved(at)]);
    context(ctx, a, at);
    let p = super::tests::text_control(ctx, a, item, 0.);
    gesture(ctx, a, p, p);
    for _ in 0..3 {
        tick(ctx, a, vec![]);
    }
}

#[test]
fn link_badges_pointer_and_undo() -> Result<()> {
    let ctx = Context::default();
    let doc = parse(crate::SAMPLE)?;
    let mut a = sample(&ctx, doc.clone());
    Style {
        mode: Mode::Straight,
        visible: true,
    }
    .set(&ctx);
    let origin = a.canvas.offset;
    click_item(&ctx, &mut a, pos2(425., 40.) + origin, "隐藏此连线");
    assert_eq!(a.doc["extra"]["linkPresentation"]["2"]["hidden"], true);
    let pill = pos2(251., 15.) + origin;
    click_item(&ctx, &mut a, pill, "重命名连线");
    assert!(a.canvas.rename_link.is_some());
    tick(&ctx, &mut a, vec![Input::Text("  预览  ".into())]);
    tick(
        &ctx,
        &mut a,
        vec![Input::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(a.canvas.rename_link.is_none());
    assert_eq!(a.doc["extra"]["linkPresentation"]["2"]["label"], "预览");
    // 单击标签不启动第二次连接。改名、显示各自只有一次撤销。
    click_item(&ctx, &mut a, pill, "显示此连线");
    assert_eq!(
        a.doc["extra"]["linkPresentation"]["2"],
        json!({"label":"预览"})
    );
    assert_eq!(a.undo.len(), 3);
    for _ in 0..3 {
        a.history(false);
    }
    assert_eq!(a.doc, doc);
    Ok(())
}

#[test]
fn link_badges_modern_and_invalid() -> Result<()> {
    let mut g = json!({"links":[{"id":3,"parentId":75,"vendor":true}],"version":1});
    let old = g.clone();
    let id = json!(3);
    for change in [
        presentation::Change::Hide(true),
        presentation::Change::Rename(" A ".into()),
    ] {
        presentation::update(&mut g, &id, change)?;
    }
    assert_eq!(g["links"][0]["label"], "A");
    assert_eq!(g["links"][0]["hidden"], true);
    presentation::update(&mut g, &id, presentation::Change::Hide(false))?;
    presentation::update(&mut g, &id, presentation::Change::Rename("  ".into()))?;
    assert_eq!(g, old);
    let mut doc = parse(crate::SAMPLE)?;
    doc["extra"]["linkPresentation"] = json!(["bad"]);
    let mut app = App::new(doc.clone(), None, String::new());
    assert!(
        app.action(Action::LinkAppearance(id, presentation::Change::Hide(true)))
            .is_err()
    );
    assert!(app.undo.is_empty() && app.doc == doc);
    Ok(())
}

/// 仅在内存中隐藏每张画布的第一条边，回读、绘制和撤销后必须回到原件。
#[test]
fn link_badges_local_scopes() -> Result<()> {
    let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let (mut files, mut scopes, mut modern) = (0, 0, 0);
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
        let ctx = Context::default();
        files += 1;
        for sub in std::iter::once(None).chain((0..subgraphs(&doc).len()).map(Some)) {
            a.navigate(sub);
            let Some(l) = list(&a.g()["links"]).first() else {
                continue;
            };
            let id = slot(l, 0).clone();
            modern += usize::from(l.is_object());
            let hidden = presentation::get(a.g(), l)["hidden"] == true;
            a.action(Action::LinkAppearance(
                id,
                presentation::Change::Hide(!hidden),
            ))?;
            tick(&ctx, &mut a, vec![]);
            let copy = parse(&a.doc.to_string())?;
            let g = graph(&copy, sub);
            ensure!(
                (presentation::get(g, &g["links"][0])["hidden"] == true) != hidden,
                "显隐状态丢失"
            );
            a.history(false);
            ensure!(a.doc == doc, "撤销后原件不同");
            scopes += 1;
        }
    }
    println!(
        "link_badges_local files={files} scopes={scopes} modern={modern} submitted=0 written=0"
    );
    Ok(())
}

#[test]
fn link_badges_graph_conversion() -> Result<()> {
    let doc = labelled_example()?;
    // 包含共同输出和目标，分别覆盖内部边、引入边、引出边和未触碰的边。
    let (packed, selected) = crate::subgraph::pack(&doc, None, &[0, 4], &Default::default())?;
    let (restored, _) = crate::subgraph::unpack(&packed, None, &selected, &V::Null)?;
    verify_links(&restored)?;
    let labels = |g: &V| {
        let mut result: Vec<_> = list(&g["links"])
            .iter()
            .filter_map(|link| {
                let data = presentation::get(g, link);
                if data["hidden"] != true && data["label"].is_null() {
                    return None;
                }
                Some((
                    data["hidden"] == true,
                    text(&data["label"]).to_owned(),
                    slot(link, 4).as_u64(),
                ))
            })
            .collect();
        result.sort();
        result
    };
    assert_eq!(labels(&doc), labels(&restored));
    Ok(())
}

/// 用按下、拖动和松开三帧走完整输入分发，不能只比路径求交函数。
fn box_drag(ctx: &Context, a: &mut App, rect: [f32; 4], mods: Modifiers) {
    let [x, y, w, h] = rect;
    let start = pos2(x, y) * a.canvas.zoom + a.canvas.offset;
    let end = start + vec2(w, h) * a.canvas.zoom;
    let button = |pos, pressed| Input::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: mods,
    };
    tick(
        ctx,
        a,
        vec![
            Input::ModifiersChanged(mods),
            Input::PointerMoved(start),
            button(start, true),
        ],
    );
    tick(
        ctx,
        a,
        vec![Input::ModifiersChanged(mods), Input::PointerMoved(end)],
    );
    tick(
        ctx,
        a,
        vec![Input::ModifiersChanged(mods), button(end, false)],
    );
    tick(ctx, a, vec![Input::ModifiersChanged(Modifiers::NONE)]);
}

fn picked(a: &App) -> Vec<u64> {
    let mut out = vec![];
    if let Some(selection) = &a.canvas.wires {
        out.extend(selection.edges.iter().map(|l| slot(l, 0).as_u64().unwrap()));
    }
    out.sort_unstable();
    out
}

fn pick_doc(name: &str) -> Result<V> {
    let mut doc = parse(match name {
        "gradient" => crate::SAMPLE,
        "shared" | "stacked-reroutes" => include_str!("../../examples/stacked-reroutes.json"),
        "link-badges" => include_str!("../../examples/link-badges.json"),
        _ => anyhow::bail!("未知样例"),
    })?;
    if name == "stacked-reroutes" {
        doc["extra"]["linkPresentation"] = json!({"6":{"hidden":true,"label":"Branch"}});
    }
    Ok(doc)
}

#[test]
fn marquee_browser_events() -> Result<()> {
    let reference: V = serde_json::from_str(include_str!("../../scripts/compat/marquee.json"))?;
    let mut count = 0;
    let mut positives = 0;
    let mut misses = vec![];
    for (name, rows) in reference.as_object().unwrap() {
        let doc = pick_doc(name)?;
        // 每次重置选择与工具条。前一次框选完成后弹出的工具条不应被下一次当作画布。
        for row in list(rows) {
            let ctx = Context::default();
            let mut a = sample(&ctx, doc.clone());
            Style::parse(&text(&row["mode"]).to_lowercase())?.set(&ctx);
            let mods = Modifiers::COMMAND
                | match text(&row["mod"]) {
                    "alt" => Modifiers::ALT,
                    "shift" => Modifiers::SHIFT,
                    _ => Modifiers::NONE,
                };
            let rect = serde_json::from_value(row["rect"].clone())?;
            box_drag(&ctx, &mut a, rect, mods);
            if a.doc != doc || !a.undo.is_empty() {
                misses.push(format!("{name} {row} unexpectedly edited"));
            }
            let ids = picked(&a);
            if json!(ids) != row["ids"] {
                misses.push(format!("{name} {row} picked {ids:?}"));
            }
            positives += usize::from(!ids.is_empty());
            count += 1;
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("; "));
    assert_eq!(count, 224);
    println!("marquee_browser cases={count} positive={positives} edits=0");
    Ok(())
}

fn pick_key(ctx: &Context, a: &mut App, key: Key) {
    for pressed in [true, false] {
        tick(
            ctx,
            a,
            vec![Input::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
    }
}

/// 从子图边界拖向可连接的真实插槽。取消后即使松手也不能提交连线，
/// 只有松开 Esc 再按一次才回父图。重复拖线对照确保测试命中了有效插槽。
#[test]
fn subgraph_escape_cancels_wire_before_navigation() -> Result<()> {
    let ctx = Context::default();
    let mut a = App::new(parse(crate::SAMPLE)?, None, String::new());
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    a.canvas.selected = vec![3, 4];
    a.action(Action::Pack)?;
    a.action(Action::Open(4))?;
    tick(&ctx, &mut a, vec![]);
    let before = a.doc.clone();
    let depth = a.undo.len();
    let [x, y] = pair(&a.g()["inputNode"]["bounding"]);
    let from = pos2(x + 160., y + 58.) * a.canvas.zoom + a.canvas.offset;
    let to = pos2(628., 177.) * a.canvas.zoom + a.canvas.offset;
    let button = |pos, pressed| Input::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let escape = |pressed| Input::Key {
        key: Key::Escape,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    a.canvas.selected = vec![0];
    tick(
        &ctx,
        &mut a,
        vec![Input::PointerMoved(from), button(from, true)],
    );
    tick(&ctx, &mut a, vec![Input::PointerMoved(to)]);
    assert!(a.canvas.dragging());
    for pressed in [true, true, false] {
        tick(&ctx, &mut a, vec![escape(pressed)]);
        assert_eq!(a.sub, Some(0));
        assert!(!a.canvas.dragging());
        assert_eq!(a.canvas.selected, [0]);
    }
    tick(&ctx, &mut a, vec![button(to, false)]);
    assert!(a.doc == before && a.undo.len() == depth && a.search.is_none());
    gesture(&ctx, &mut a, from, to);
    assert_eq!(list(&a.g()["inputs"][1]["linkIds"]).len(), 2);
    a.history(false);
    assert_eq!(a.doc, before);
    pick_key(&ctx, &mut a, Key::Escape);
    assert!(a.sub.is_none() && a.canvas.selected == [4]);
    Ok(())
}

#[test]
fn marquee_toolbar_shared_and_hidden() -> Result<()> {
    for hide in [false, true] {
        for name in ["shared", "stacked-reroutes"] {
            let ctx = Context::default();
            let doc = pick_doc(name)?;
            let mut a = sample(&ctx, doc.clone());
            box_drag(&ctx, &mut a, [260., 1., 28., 98.], Modifiers::COMMAND);
            let ids = if name == "shared" {
                vec![2, 6]
            } else {
                vec![2]
            };
            assert_eq!(picked(&a), ids);
            for _ in 0..3 {
                tick(&ctx, &mut a, vec![]);
            }
            let p = super::tests::text_control(
                &ctx,
                &mut a,
                if hide {
                    "隐藏选中线"
                } else {
                    "断开选中线"
                },
                0.,
            );
            gesture(&ctx, &mut a, p, p);
            assert_eq!(a.undo.len(), 1, "{name} {hide} {}", a.status);
            assert!(a.canvas.wires.is_none());
            assert_eq!(list(&a.doc["nodes"]).len(), list(&doc["nodes"]).len());
            for id in ids {
                if hide {
                    assert_eq!(
                        a.doc["extra"]["linkPresentation"][id.to_string()]["hidden"],
                        true
                    );
                    assert_eq!(a.doc["links"], doc["links"]);
                } else {
                    assert!(list(&a.doc["links"]).iter().all(|l| slot(l, 0) != id));
                }
            }
            if name == "stacked-reroutes" {
                assert_eq!(
                    a.doc["extra"]["linkPresentation"]["6"],
                    doc["extra"]["linkPresentation"]["6"]
                );
                assert!(list(&a.doc["links"]).iter().any(|l| slot(l, 0) == 6));
            }
            verify_links(&a.doc)?;
            crate::routes::Routes::read(&a.doc)?;
            let after = a.doc.clone();
            a.history(false);
            assert_eq!(a.doc, doc);
            a.history(true);
            assert_eq!(a.doc, after);
        }
    }
    Ok(())
}

#[test]
fn marquee_keys_rollback_and_cpu() -> Result<()> {
    let ctx = Context::default();
    let doc = pick_doc("shared")?;
    let mut a = sample(&ctx, doc.clone());
    let rect = [296., 265., -44., -261.];
    box_drag(&ctx, &mut a, rect, Modifiers::COMMAND);
    assert_eq!(picked(&a), [2, 3, 6]);
    pick_key(&ctx, &mut a, Key::Escape);
    assert!(picked(&a).is_empty() && a.doc == doc);
    box_drag(&ctx, &mut a, rect, Modifiers::COMMAND);
    let mut cpu = crate::native::Cpu::new();
    let path = std::env::var_os("BETTER_CUI_PICK_SCREEN").map(PathBuf::from);
    ensure!(path.as_ref().is_none_or(|p| !p.exists()), "截图已存在");
    #[cfg(all(windows, feature = "metrics"))]
    let mut meter = crate::metrics::Meter::new()?;
    for i in 0..8 {
        cpu.snapshot(&mut a, if i == 7 { path.as_deref() } else { None })?;
        #[cfg(all(windows, feature = "metrics"))]
        meter.sample()?;
    }
    #[cfg(all(windows, feature = "metrics"))]
    meter.report()?;
    assert_eq!(picked(&a), [2, 3, 6]);
    // 本机旧图中存在普通输出冗余引用。用户只断开选中的几条边时，
    // 其它端口仍应保持原样，不应自动修补，也不能放过输入端本身损坏。
    let mut legacy = doc.clone();
    legacy["nodes"][2]["outputs"][0]["links"] = json!([1, 999]);
    let edited = a.canvas.wires.as_ref().unwrap().apply(&legacy, false)?;
    assert_eq!(
        edited["nodes"][2]["outputs"][0],
        legacy["nodes"][2]["outputs"][0]
    );
    assert_eq!(repair_outputs(&edited)?.1, 1);
    legacy["nodes"][3]["inputs"][0]["link"] = json!(999);
    assert!(
        a.canvas
            .wires
            .as_ref()
            .unwrap()
            .apply(&legacy, false)
            .is_err()
    );
    let mut stale = doc.clone();
    stale["links"][2][1] = json!(998);
    assert!(
        a.canvas
            .wires
            .as_ref()
            .unwrap()
            .apply(&stale, false)
            .is_err()
    );
    let mut invalid = doc.clone();
    invalid["extra"]["linkPresentation"]["3"] = json!("bad");
    assert!(
        a.canvas
            .wires
            .as_ref()
            .unwrap()
            .apply(&invalid, true)
            .is_err()
    );
    pick_key(&ctx, &mut a, Key::Delete);
    assert_eq!(list(&a.doc["links"]).len(), 3);
    assert_eq!(a.undo.len(), 1);
    a.history(false);
    assert_eq!(a.doc, doc);
    println!("marquee_cpu samples=8 stale=reject invalid=reject undo=match");
    Ok(())
}

#[test]
fn marquee_local_edit_copies() -> Result<()> {
    let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let mut prior_issues = 0;
    let (mut files, mut scopes, mut picked_scopes, mut subgraphs_picked, mut edges) =
        (0, 0, 0, 0, 0);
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
        let ctx = Context::default();
        files += 1;
        for sub in std::iter::once(None).chain((0..subgraphs(&doc).len()).map(Some)) {
            a.navigate(sub);
            scopes += 1;
            for _ in 0..3 {
                tick(&ctx, &mut a, vec![]);
            }
            let centers = a
                .geometry
                .as_ref()
                .context("没有画布")?
                .wire_test_centers(a.g());
            for pt in centers {
                a.canvas.zoom = 1.;
                a.canvas.fit = false;
                a.canvas.offset = pos2(600., 400.) - pt;
                tick(&ctx, &mut a, vec![]);
                box_drag(
                    &ctx,
                    &mut a,
                    [pt.x - 12., pt.y - 12., 24., 24.],
                    Modifiers::COMMAND,
                );
                ensure!(a.doc == doc, "框选修改了工作流");
                let Some(wires) = &a.canvas.wires else {
                    continue;
                };
                let original = a.g();
                prior_issues += usize::from(verify_links(original).is_err());
                let hidden = wires.apply(original, true)?;
                let detached = wires.apply(original, false)?;
                // v1 把 hidden 放在线对象本身，v0.4 则保留原数组。按原图独立构造
                // 允许变化的字段，同时检查未选中的边及断线后剩余边的顺序。
                let mut expected = original["links"].clone();
                let mut remaining = vec![];
                for (i, l) in list(&original["links"]).iter().enumerate() {
                    let after = &hidden["links"][i];
                    if wires.edges.contains(l) {
                        if l.is_object() {
                            expected[i]["hidden"] = json!(true);
                        }
                        ensure!(
                            presentation::get(&hidden, after)["hidden"] == true,
                            "缺失标签"
                        );
                    } else {
                        ensure!(
                            presentation::get(original, l) == presentation::get(&hidden, after),
                            "改变了其他分支的显示"
                        );
                        remaining.push(l.clone());
                    }
                }
                ensure!(expected == hidden["links"], "隐藏修改了其他字段");
                ensure!(
                    remaining == list(&detached["links"]),
                    "断开后剩余连接不匹配"
                );
                edges += wires.edges.len();
                picked_scopes += 1;
                subgraphs_picked += usize::from(sub.is_some());
                a.action(Action::HideWires)?;
                a.history(false);
                ensure!(a.doc == doc, "撤销未恢复工作流");
                break;
            }
        }
    }
    println!(
        "marquee_local files={files} scopes={scopes} selected_scopes={picked_scopes} sub_selected={subgraphs_picked} edges={edges} existing_index_issues={prior_issues} submitted=0 written=0"
    );
    Ok(())
}

/// 四种显示模式和多档缩放下，直接检查 CPU 帧缓冲。悬停第二个标签应
/// 露出它独有的分线点和公共根点。移开后包含圆心和描边的小块应逐像素还原。
#[test]
fn badge_reveal_cpu_enter_leave() -> Result<()> {
    let doc = labelled_example()?;
    let mut app = App::new(doc.clone(), None, String::new());
    let mut cpu = crate::native::Cpu::new();
    app.canvas.fit = false;
    #[cfg(all(windows, feature = "metrics"))]
    let mut meter = crate::metrics::Meter::new()?;
    let mut frames = 0;
    let mut time = 0.;
    for mode in ["spline", "linear", "straight", "hidden"] {
        Style::parse(mode)?.set(&cpu.ctx);
        for z in [0.55, 0.85, 1.35] {
            app.canvas.zoom = z;
            app.canvas.offset = vec2(690., 390.) - vec2(430., 70.) * z;
            let at = |x, y| pos2(x, y) * z + vec2(690., 390.) - vec2(430., 70.) * z;
            let sample = |cpu: &crate::native::Cpu| {
                let mut pixels = vec![];
                for center in [at(325., 110.), at(400., -95.)] {
                    for y in center.y as usize - 16..=center.y as usize + 16 {
                        let i = y * 1440 + center.x as usize;
                        pixels.extend_from_slice(&cpu.test_pixels()[i - 16..=i + 16]);
                    }
                }
                pixels
            };
            let away = at(460., -30.);
            let mut baseline = vec![];
            // 指针坐标取标签内侧，允许两端字体宽度不同。两次命中间让画布退出悬停。
            for (i, p) in [away, away, away, at(256., 37.), away, at(590., -142.), away]
                .into_iter()
                .enumerate()
            {
                time += 0.05;
                cpu.camera_frame(&mut app, time, vec![Input::PointerMoved(p)]);
                frames += 1;
                #[cfg(all(windows, feature = "metrics"))]
                meter.sample()?;
                if i == 2 {
                    baseline = sample(&cpu);
                }
                if i < 3 {
                    continue;
                }
                let current = sample(&cpu);
                for (part, (a, b)) in current.chunks(1089).zip(baseline.chunks(1089)).enumerate() {
                    let diff = a.iter().zip(b).filter(|(x, y)| x != y).count();
                    if i % 2 == 1 && mode != "hidden" {
                        assert!(
                            diff > 60,
                            "{mode} zoom={z} frame={i} part={part} diff={diff}"
                        );
                    } else {
                        assert_eq!(diff, 0, "{mode} zoom={z} frame={i} part={part}");
                    }
                }
                if i == 3
                    && mode == "spline"
                    && z == 0.85
                    && let Some(path) = std::env::var_os("BETTER_CUI_REVEAL_PNG")
                {
                    let file = std::fs::File::create_new(path)?;
                    image::write_buffer_with_format(
                        &mut std::io::BufWriter::new(file),
                        cpu.test_pixels().as_flattened(),
                        1440,
                        900,
                        image::ColorType::Rgba8,
                        image::ImageFormat::Png,
                    )?;
                }
            }
        }
    }
    #[cfg(all(windows, feature = "metrics"))]
    meter.report()?;
    assert_eq!(app.doc, doc);
    assert!(app.undo.is_empty());
    println!("badge_reveal_cpu frames={frames} modes=4 scales=3 ends=2 restored=exact undo=0");
    Ok(())
}
