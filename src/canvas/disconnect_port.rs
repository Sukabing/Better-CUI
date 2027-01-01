//! 端口上的 Ctrl+Alt 手势。按边表确定实际受影响的下游，隐藏标记和
//! 悬空路径不参与执行图，但仍须随端口断开。先在局部副本完成整次编辑。
use crate::graph::*;
use crate::routes::{Routes, floating::Floating};
use anyhow::{Result, ensure};
use serde_json::{Value as V, json};

/// 返回当前层新画布和断开的边数。空端口不应新增撤销记录。
pub(crate) fn disconnect_port(
    doc: &V,
    sub: Option<usize>,
    index: usize,
    socket: usize,
    out: bool,
) -> Result<Option<(V, usize)>> {
    let g = graph(doc, sub);
    let end = (Some(index), socket);
    let node = endpoint_id(g, end, out);
    ensure!(
        !node.is_null() && endpoint_port(g, end, out).is_object(),
        "端口已变化"
    );
    let side = if out { 1 } else { 3 };
    let attached = |link: &V| slot(link, side) == node && slot(link, side + 1) == socket;
    let edges = list(&g["links"]);
    let count = edges.iter().filter(|l| attached(l)).count()
        + list(&g["floatingLinks"])
            .iter()
            .filter(|l| attached(l))
            .count();
    if count == 0 {
        return Ok(None);
    }
    // 重复 ID 或断裂的双向引用不能通过删除来掩盖。只允许旧文档原有的
    // 输出反向索引缺陷，修补只用于验证，不改变其它端口的保存值。
    let old_errors = if verify_links(g).is_err() {
        repair_outputs(g)?.1
    } else {
        0
    };
    let mut routes = Routes::read(g)?;
    let previous = routes.floating.len();
    routes.floating.retain(|f| !attached(&f.link));
    let mut rewrite = routes.floating.len() != previous;
    let mut next = g.clone();
    let mut removed = vec![];
    let paths = std::mem::take(&mut routes.paths);
    for (link, path) in edges.iter().zip(paths) {
        if attached(link) {
            removed.push((link, path));
        } else {
            routes.paths.push(path);
        }
    }

    // 原版输入断开只在末端分线点不再供其他分支使用时留下可续接的线头。
    // 断开输出时保留原图 parentId 链。多个下游可以共用一段悬空路径，
    // 甚至共用末端。移动公共点时所有分支应该一起跟随。
    for (link, path) in removed {
        let other = if out { 3 } else { 1 };
        // 虚拟边界不是可挂起的节点。此时仅断开原有边和清理其路径。
        let regular = list(&g["nodes"])
            .iter()
            .any(|n| &n["id"] == slot(link, other));
        if let Some(&tip) = path.last()
            && regular
            && (out
                || (!routes.paths.iter().any(|p| p.contains(&tip))
                    && !routes.floating.iter().any(|f| f.path.contains(&tip))))
        {
            let mut loose = json!({
                "id": next_id(&mut next, false)?,
                "origin_id": -1, "origin_slot": -1, "target_id": -1, "target_slot": -1,
                "type": slot(link, 5),
            });
            set_slot(&mut loose, other, slot(link, other).clone());
            set_slot(&mut loose, other + 1, slot(link, other + 1).clone());
            routes.floating.push(Floating { link: loose, path });
            rewrite = true;
        }
        disconnect(&mut next, slot(link, 0));
    }
    if rewrite {
        routes.write(&mut next)?;
    }
    if verify_links(&next).is_err() {
        ensure!(
            old_errors > 0 && repair_outputs(&next)?.1 <= old_errors,
            "断线产生了无效引用"
        );
    }
    Routes::read(&next)?;
    Ok(Some((next, count)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::routes::floating;
    use egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

    fn sample() -> V {
        json!({"version":0.4, "last_link_id":2, "last_node_id":3, "nodes":[
            {"id":1,"type":"Source","pos":[0,60],"size":[200,100],"inputs":[],
             "outputs":[{"type":"IMAGE","name":"IMAGE","links":[1,2]}]},
            {"id":2,"type":"Consumer","pos":[520,0],"size":[200,100],"outputs":[],
             "inputs":[{"type":"IMAGE","name":"IMAGE","link":1}]},
            {"id":3,"type":"Consumer","pos":[520,216],"size":[200,100],"outputs":[],
             "inputs":[{"type":"IMAGE","name":"IMAGE","link":2}]}
        ],"links":[[1,1,0,2,0,"IMAGE"],[2,1,0,3,0,"IMAGE"]]})
    }

    #[test]
    fn shared_reroutes_remain_reconnectable() -> Result<()> {
        let mut g = sample();
        let mut paths = Routes::read(&g)?;
        paths.points = vec![
            json!({"id":7,"pos":[310,140]}),
            json!({"id":8,"pos":[420,130]}),
        ];
        paths.paths = vec![vec![7, 8], vec![7, 8]];
        paths.write(&mut g)?;
        // 仅断开其中一个输入时，末端仍由另一条边占用，不能多出一个线头。
        let (one, n) = disconnect_port(&g, None, 1, 0, false)?.unwrap();
        assert_eq!(n, 1);
        let left = Routes::read(&one)?;
        assert!(left.floating.is_empty());
        assert_eq!(left.paths, [vec![7, 8]]);
        let (last, _) = disconnect_port(&one, None, 2, 0, false)?.unwrap();
        let held = Routes::read(&last)?;
        assert!(held.floating[0].out());
        assert_eq!(held.floating[0].path, [7, 8]);
        let (clean, n) = disconnect_port(&last, None, 0, 0, true)?.unwrap();
        assert_eq!(n, 1);
        assert!(Routes::read(&clean)?.points.is_empty());

        // 原版允许多条下游浮线共用末端。输出拖回此点只保留命中点及其后缀。
        let doc = json!({"definitions":{"subgraphs":[g]}});
        let (mut changed, n) = disconnect_port(&doc, Some(0), 0, 0, true)?.unwrap();
        assert_eq!(n, 2);
        let parked = Routes::read(&changed)?;
        assert_eq!(parked.floating.len(), 2);
        assert!(parked.floating.iter().all(|f| !f.out() && f.path == [7, 8]));
        floating::finish(
            &mut changed,
            parked.floating[0].link["id"].as_u64().unwrap(),
            (Some(0), 0),
            None,
        )?;
        verify_links(&changed)?;
        let attached = Routes::read(&changed)?;
        assert!(attached.floating.is_empty());
        assert_eq!(attached.paths, [vec![8], vec![8]]);
        Ok(())
    }

    #[test]
    fn mixed_hidden_and_parked_links_share_one_port() -> Result<()> {
        let mut doc = sample();
        presentation::update(&mut doc, &json!(1), presentation::Change::Hide(true))?;
        let (mut doc, _) = floating::park(
            &doc,
            None,
            crate::relink::LinkStart::Output((Some(0), 0)),
            pos2(280., 20.),
        )?;
        let (next, n) = disconnect_port(&doc, None, 0, 0, true)?.unwrap();
        assert_eq!(n, 3);
        assert!(list(&next["links"]).is_empty());
        assert!(Routes::read(&next)?.floating.is_empty());
        assert!(disconnect_port(&next, None, 0, 0, true)?.is_none());
        assert!(presentation::get(&doc, &doc["links"][0])["hidden"] == true);
        doc["nodes"][1]["inputs"][0]["link"] = json!(77);
        assert!(disconnect_port(&doc, None, 0, 0, true).is_err());
        Ok(())
    }

    // 从真实输出圆心获取按下位置。无需暴露 App 的视口，也不固定缩放、侧栏宽度。
    fn frame(ctx: &Context, app: &mut App, events: Vec<Event>) -> Vec<Pos2> {
        let raw = RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            ..Default::default()
        };
        let mut result = ctx.run_ui(raw, |ui| app.ui(ui));
        result.textures_delta.clear();
        result
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) if circle.fill == super::super::wire("IMAGE") => {
                    Some(circle.center)
                }
                _ => None,
            })
            .collect()
    }

    fn button(pos: Pos2, pressed: bool, modifiers: Modifiers) -> Vec<Event> {
        vec![
            Event::ModifiersChanged(modifiers),
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers,
            },
        ]
    }

    fn keypress(ctx: &Context, app: &mut App, key: Key) {
        for pressed in [true, false] {
            let modifiers = if pressed {
                Modifiers::COMMAND
            } else {
                Modifiers::NONE
            };
            frame(
                ctx,
                app,
                vec![
                    Event::ModifiersChanged(modifiers),
                    Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers,
                    },
                ],
            );
        }
    }

    #[test]
    fn shared_root_reconnect_and_history() -> Result<()> {
        use crate::relink::LinkStart;
        let g = parse(include_str!("../../examples/reroute-branches.json"))?;
        let (detached, count) = disconnect_port(&g, None, 0, 0, true)?.unwrap();
        assert_eq!(count, 3);
        let loose = Routes::read(&detached)?;
        assert_eq!(loose.points.len(), 3);
        assert_eq!(loose.floating[0].path, [1, 2]);
        assert_eq!(loose.floating[1].path, [1, 3]);
        let mut leaf = detached.clone();
        LinkStart::Upstream(2).apply(&mut leaf, (Some(0), 0))?;
        let routes = Routes::read(&leaf)?;
        assert_eq!(routes.paths.last().unwrap(), &[2]);
        assert_eq!(routes.floating[0].path, [1, 3]);
        assert_eq!(list(&leaf["links"]).len(), 5);
        // 对照浏览器鼠标从输出拖回公共祖先。两个下游一起恢复，直连边不会复活。
        let mut root = detached;
        LinkStart::Upstream(1).apply(&mut root, (Some(0), 0))?;
        let routes = Routes::read(&root)?;
        assert_eq!(&routes.paths[4..], &[vec![1, 2], vec![1, 3]]);
        assert!(routes.floating.is_empty());
        assert_eq!(list(&root["links"]).len(), 6);
        verify_links(&root)?;
        Ok(())
    }

    #[test]
    fn port_tree_real_mouse_drag_and_undo() -> Result<()> {
        let mut doc = sample();
        let mut paths = Routes::read(&doc)?;
        paths.points = vec![
            json!({"id":1,"pos":[300,100]}),
            json!({"id":2,"pos":[440,50]}),
            json!({"id":3,"pos":[435,218]}),
        ];
        paths.paths = vec![vec![1, 2], vec![1, 3]];
        paths.write(&mut doc)?;
        let ctx = Context::default();
        let mut app = App::new(doc.clone(), None, String::new());
        for _ in 0..4 {
            frame(&ctx, &mut app, vec![]);
        }
        let pts = frame(&ctx, &mut app, vec![]);
        let src = *pts.iter().min_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
        let right = pts.iter().max_by(|a, b| a.x.total_cmp(&b.x)).unwrap().x;
        let geo = super::super::Geometry::new(&app.doc, &V::Null, &[]);
        let z = (right - src.x) / (geo.ports[1].at.x - geo.ports[0].at.x);
        let joint = src + (pos2(300., 100.) - geo.ports[0].at) * z;
        let chord = Modifiers::CTRL | Modifiers::ALT | Modifiers::COMMAND;
        frame(&ctx, &mut app, button(src, true, chord));
        frame(&ctx, &mut app, button(src, false, Modifiers::NONE));
        let loose = app.doc.clone();
        assert_eq!(Routes::read(&loose)?.floating.len(), 2);
        let drag = |app: &mut App, start: Pos2, end: Pos2| {
            frame(&ctx, app, button(start, true, Modifiers::NONE));
            frame(&ctx, app, vec![Event::PointerMoved(start.lerp(end, 0.5))]);
            frame(&ctx, app, vec![Event::PointerMoved(end)]);
            frame(&ctx, app, button(end, false, Modifiers::NONE));
        };
        drag(&mut app, joint, joint + vec2(30., 10.));
        let moved = Routes::read(&app.doc)?;
        assert_ne!(moved.points[0]["pos"], json!([300, 100]));
        assert_eq!(moved.floating[0].path, [1, 2]);
        assert_eq!(moved.floating[1].path, [1, 3]);
        keypress(&ctx, &mut app, Key::Z);
        assert_eq!(app.doc, loose);
        drag(&mut app, src, joint);
        let attached = app.doc.clone();
        assert_eq!(Routes::read(&attached)?.paths, [vec![1, 2], vec![1, 3]]);
        keypress(&ctx, &mut app, Key::Z);
        assert_eq!(app.doc, loose);
        keypress(&ctx, &mut app, Key::Z);
        assert_eq!(app.doc, doc);
        keypress(&ctx, &mut app, Key::Y);
        assert_eq!(app.doc, loose);
        keypress(&ctx, &mut app, Key::Y);
        assert_eq!(app.doc, attached);
        Ok(())
    }

    /// 使用脚本生成的原版窗口回放。只核对图的连线拓扑，标题、缓存和浮点
    /// 视口由各自前端生成，不发起后端任务，也不读取本机工作流目录。
    #[test]
    #[ignore = "需要 scripts/compat/port_disconnect.py"]
    fn browser_port_tree() -> Result<()> {
        use crate::relink::LinkStart;
        let path = std::path::PathBuf::from(std::env::var("BETTER_CUI_PORT_CASES")?);
        let topology = |g: &V| -> Result<V> {
            verify_links(g)?;
            let routes = Routes::read(g)?;
            let mut links: Vec<_> = list(&g["links"])
                .iter()
                .zip(routes.paths)
                .map(|(link, path)| {
                    json!([(0..6).map(|i| slot(link, i)).collect::<Vec<_>>(), path])
                })
                .collect();
            links.sort_by_key(|pair| key(&pair[0][0]));
            let mut loose: Vec<_> = routes
                .floating
                .iter()
                .map(|f| json!([(0..6).map(|i| slot(&f.link, i)).collect::<Vec<_>>(), f.path]))
                .collect();
            loose.sort_by_key(|pair| key(&pair[0][0]));
            Ok(json!([links, loose]))
        };
        for name in [
            "output",
            "input",
            "leaf",
            "root",
            "shared",
            "clear",
            "move",
            "continued",
        ] {
            let read = |kind: &str| load(&path.join(format!("{name}-{kind}.json")));
            let source = read("before")?;
            let index = |id: u64| {
                list(&source["nodes"])
                    .iter()
                    .position(|n| n["id"] == id)
                    .unwrap()
            };
            let (mut changed, _) = disconnect_port(
                &source,
                None,
                index(if name == "input" { 5 } else { 1 }),
                0,
                name != "input",
            )?
            .unwrap();
            assert_eq!(
                topology(&changed)?,
                topology(&read("down")?)?,
                "{name} down"
            );
            match name {
                "root" | "leaf" | "shared" => {
                    LinkStart::Upstream(if name == "root" { 1 } else { 2 })
                        .apply(&mut changed, (Some(index(1)), 0))?;
                }
                "clear" => {
                    changed = disconnect_port(&changed, None, index(5), 0, false)?
                        .unwrap()
                        .0
                }
                "continued" => wire(&mut changed, (Some(index(1)), 0), (Some(index(5)), 0))?,
                "move" => {
                    let original = Routes::read(&changed)?.points;
                    let moved = Routes::read(&read("after")?)?.points;
                    assert_ne!(original[0]["pos"], moved[0]["pos"]);
                    let delta = egui::Pos2::from(pair(&moved[0]["pos"]))
                        - egui::Pos2::from(pair(&original[0]["pos"]));
                    crate::routes::translate(
                        &mut changed,
                        &std::collections::HashSet::from([1]),
                        delta,
                    )?;
                }
                _ => {}
            }
            let after = read("after")?;
            assert_eq!(topology(&changed)?, topology(&after)?, "{name} after");
            for point in Routes::read(&changed)?.points {
                let expected = Routes::read(&after)?
                    .points
                    .into_iter()
                    .find(|p| p["id"] == point["id"])
                    .unwrap();
                assert!(
                    egui::Pos2::from(pair(&point["pos"]))
                        .distance(egui::Pos2::from(pair(&expected["pos"])))
                        < 0.001
                );
            }
            write_new_json(&path.join(format!("{name}-rust.json")), &changed)?;
        }
        println!("browser_port_tree cases=8 down=8 after=8");
        Ok(())
    }
    #[test]
    fn ctrl_alt_breaks_on_press_and_undoes_as_one_edit() {
        let ctx = Context::default();
        let mut app = App::new(sample(), None, String::new());
        for _ in 0..4 {
            frame(&ctx, &mut app, vec![]);
        }
        let src = app.doc.clone();
        let pts = frame(&ctx, &mut app, vec![]);
        assert_eq!(pts.len(), 3);
        let at = *pts.iter().min_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
        let chord = Modifiers::CTRL | Modifiers::ALT | Modifiers::COMMAND;
        frame(&ctx, &mut app, button(at, true, chord));
        assert!(list(&app.doc["links"]).is_empty());
        let detached = app.doc.clone();
        frame(&ctx, &mut app, button(at, false, Modifiers::NONE));
        assert_eq!(app.doc, detached);
        keypress(&ctx, &mut app, Key::Z);
        assert_eq!(app.doc, src);
        keypress(&ctx, &mut app, Key::Y);
        assert_eq!(app.doc, detached);
        keypress(&ctx, &mut app, Key::Z);
        // 输入端只影响本条。按下与松开可合并到一个 egui 帧。
        let input = *pts.iter().min_by(|a, b| a.y.total_cmp(&b.y)).unwrap();
        let mut events = button(input, true, chord);
        events.extend(button(input, false, Modifiers::NONE));
        frame(&ctx, &mut app, events);
        assert_eq!(
            list(&app.doc["links"]),
            std::slice::from_ref(&src["links"][1])
        );
        keypress(&ctx, &mut app, Key::Z);
        assert_eq!(app.doc, src);
    }
}
