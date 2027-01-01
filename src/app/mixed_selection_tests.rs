//! 对照原版在合成画布上的每次选择。节点与框使用各自独立的编号，
//! 即使两者编号相同，或删除前一项导致后续数组下标变化，也要逐个匹配。
use super::tests::tick;
use super::*;
use egui::{Context, Event as Input, Modifiers, PointerButton};

fn setup() -> (Context, App) {
    let ctx = Context::default();
    let mut doc = empty_workflow();
    doc["nodes"] = V::Array(
        [[210, 275], [576, 275], [880, 335]]
            .iter()
            .enumerate()
            .map(|(i, p)| {
                json!({
                    "id":i+1,"type":"StringConcatenate","pos":p,"size":[200,150],"flags":{},"mode":0
                })
            })
            .collect(),
    );
    doc["last_node_id"] = json!(3);
    doc["groups"] = V::Array(
        [
            [180, 180, 300, 310],
            [530, 180, 300, 310],
            [540, 550, 270, 128],
        ]
        .iter()
        .enumerate()
        .map(|(i, b)| json!({"id":i+1,"title":"Example","bounding":b,"flags":{}}))
        .collect(),
    );
    let mut a = App::new(doc, None, String::new());
    a.canvas.fit = false;
    a.canvas.zoom = 1.;
    a.canvas.offset = vec2(60., 80.);
    for _ in 0..3 {
        tick(&ctx, &mut a, vec![]);
    }
    (ctx, a)
}

/// 操作字母表与 scripts/compat/mixed_selection.py 共用。用真实输入事件回放，
/// 不把期望选区直接赋给画布。
fn act(ctx: &Context, a: &mut App, points: &V, token: &str) {
    let command = Modifiers::COMMAND | Modifiers::CTRL;
    let mods = match token.as_bytes()[0] {
        b'^' => command,
        b'+' | b'<' => Modifiers::SHIFT,
        b'*' => command | Modifiers::SHIFT,
        b'~' => Modifiers::ALT,
        _ => Modifiers::NONE,
    };
    // < 在按下后放开 Shift，> 则相反。追加选区看起点，吸附网格看终点。
    let held = match token.as_bytes()[0] {
        b'<' => Modifiers::NONE,
        b'>' => Modifiers::SHIFT,
        _ => mods,
    };
    let op = token.trim_start_matches(['^', '+', '~', '*', '<', '>']);
    let key = match op {
        "h" => Some((Key::H, Modifiers::NONE)),
        "v" => Some((Key::V, Modifiers::NONE)),
        "all" => Some((Key::A, command)),
        "pin" => Some((Key::P, Modifiers::NONE)),
        "mute" => Some((Key::M, command)),
        "del" => Some((Key::Delete, Modifiers::NONE)),
        _ => None,
    };
    if let Some((key, m)) = key {
        for pressed in [true, false] {
            let modifiers = if pressed { m } else { Modifiers::NONE };
            tick(
                ctx,
                a,
                vec![
                    Input::ModifiersChanged(modifiers),
                    Input::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers,
                    },
                ],
            );
        }
        return;
    }
    let point = |k: &str| Pos2::from(pair(&points[k])) + a.canvas.offset;
    let start = point(&op[..1]);
    let end = match &op[1..] {
        "" => start,
        "!" => start + vec2(40., 32.),
        k => point(k),
    };
    let button = |pos, pressed| Input::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: if pressed { mods } else { held },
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
    if end != start {
        for i in 1..=4 {
            tick(
                ctx,
                a,
                vec![
                    Input::ModifiersChanged(held),
                    Input::PointerMoved(start.lerp(end, i as f32 / 4.)),
                ],
            );
        }
    }
    tick(
        ctx,
        a,
        vec![Input::ModifiersChanged(held), button(end, false)],
    );
    tick(ctx, a, vec![Input::ModifiersChanged(Modifiers::NONE)]);
}

#[test]
fn mixed_selection_original_gestures() -> Result<()> {
    original_gestures(
        "mixed_selection",
        include_str!("../../scripts/compat/mixed_selection.json"),
    )
}

#[test]
fn hand_mode_original_gestures() -> Result<()> {
    original_gestures(
        "hand_mode",
        include_str!("../../scripts/compat/hand_mode.json"),
    )
}

#[test]
fn modifier_drag_original_gestures() -> Result<()> {
    original_gestures(
        "modifier_drag",
        include_str!("../../scripts/compat/modifier_drag.json"),
    )
}

/// 各组原版交互都核对对象和复制范围。手形和修饰键测试另外核对每步相机偏移，
/// 防止单纯吞掉鼠标动作的实现通过“节点没有改变”的检查。
fn original_gestures(kind: &str, fixture: &str) -> Result<()> {
    let data: V = serde_json::from_str(fixture)?;
    let mut frames = 0;
    for row in list(&data["cases"]) {
        let (ctx, mut a) = setup();
        let before = a.doc.clone();
        let name = text(&row["actions"]);
        assert_eq!(name.split_whitespace().count(), list(&row["frames"]).len());
        for (token, expected) in name.split_whitespace().zip(list(&row["frames"])) {
            act(&ctx, &mut a, &data["points"], token);
            if let Some(zoom) = expected["zoom"].as_f64() {
                assert!(
                    (a.canvas.zoom - zoom as f32).abs() < 1e-5,
                    "{name} {token} zoom {}",
                    a.canvas.zoom
                );
            }
            if let Some(hand) = expected["hand"].as_bool() {
                assert_eq!(Canvas::hand_mode(&ctx), hand, "{name} {token} tool");
                // 浏览器按双精度计算世界偏移，Rust 将其换算为屏幕位置后用 f32 保存。
                let offset = a.canvas.offset - vec2(60., 80.);
                let target = egui::Vec2::from(pair(&expected["offset"]));
                assert!(
                    (offset - target).length() < 0.001,
                    "{name} {token} pan {offset:?} vs {target:?}"
                );
            }
            for (field, coord) in [("nodes", "pos"), ("groups", "bounding")] {
                for (i, entry) in list(&expected[field]).iter().enumerate() {
                    let found = list(&a.doc[field])
                        .iter()
                        .enumerate()
                        .find(|(_, v)| v["id"] == i + 1);
                    assert_eq!(
                        entry.is_null(),
                        found.is_none(),
                        "{name} {token} {field} {i} existence"
                    );
                    if let Some((j, item)) = found {
                        let selected = if field == "nodes" {
                            a.canvas.selected.contains(&j)
                        } else {
                            a.canvas.selected_groups().contains(&j)
                        };
                        assert_eq!(entry[0], selected, "{name} {token} {field} {i} selected");
                        assert_eq!(
                            pair(&item[coord]),
                            [num(&entry[1]), num(&entry[2])],
                            "{name} {token} {field} {i} position"
                        );
                        assert_eq!(
                            entry[3],
                            crate::canvas::pinned(item),
                            "{name} {token} {field} {i} pin"
                        );
                        assert_eq!(
                            entry[4],
                            item["mode"].as_u64().unwrap_or(0),
                            "{name} {token} {field} {i} mute"
                        );
                    }
                }
            }
            if expected["copy"] != json!([0, 0]) {
                let f = crate::clipboard::selection_items(
                    &a.doc,
                    None,
                    &a.canvas.selected,
                    &a.canvas.points,
                    a.canvas.selected_groups(),
                )?;
                assert_eq!(
                    expected["copy"],
                    json!([list(&f["groups"]).len(), list(&f["nodes"]).len()]),
                    "{name} {token} copy"
                );
            }
            frames += 1;
        }
        if a.doc != before {
            let after = a.doc.clone();
            assert_eq!(a.undo.len(), 1, "{name} undo count");
            a.history(false);
            assert_eq!(a.doc, before, "{name} undo");
            a.history(true);
            assert_eq!(a.doc, after, "{name} redo");
        } else {
            assert!(a.undo.is_empty(), "{name} unexpected edit");
        }
    }
    println!(
        "{kind} cases={} frames={frames} copy=match motion=match delete=match pin=match mute=match history=match",
        list(&data["cases"]).len()
    );
    Ok(())
}

#[test]
fn mixed_selection_duplicate_includes_only_chosen_frames() -> Result<()> {
    let (ctx, mut a) = setup();
    let data: V = serde_json::from_str(include_str!("../../scripts/compat/mixed_selection.json"))?;
    for op in ["C", "^A", "+b"] {
        act(&ctx, &mut a, &data["points"], op);
    }
    let before = a.doc.clone();
    super::group_clipboard_tests::press(&ctx, &mut a, Key::D, true);
    assert_eq!(a.canvas.selected_groups(), &BTreeSet::from([3, 4]));
    assert_eq!(a.canvas.selected, vec![3]);
    assert_eq!(pair(&a.doc["groups"][3]["bounding"]), [212., 212.]);
    assert_eq!(pair(&a.doc["groups"][4]["bounding"]), [572., 582.]);
    assert_eq!(pair(&a.doc["nodes"][3]["pos"]), [608., 307.]);
    act(&ctx, &mut a, &data["points"], "del");
    assert_eq!(a.doc["nodes"], before["nodes"]);
    assert_eq!(a.doc["groups"], before["groups"]);
    a.history(false);
    a.history(false);
    assert_eq!(a.doc, before);
    // 旧下标不能让删除留下半次编辑或清空重做。
    a.canvas.select_groups(2..4);
    a.canvas.selected = vec![0];
    assert!(a.action(Action::Delete).is_err());
    assert_eq!(a.doc, before);
    assert_eq!(a.redo.len(), 2);
    Ok(())
}

/// 跨来源的 ID 可以相同。先在画布上选中两个分隔的框和中间节点，
/// 通过 egui 的剪切命令确认保留项、重新粘贴的相对偏移与整次撤销。
#[test]
fn mixed_selection_cut_roundtrip() -> Result<()> {
    let (ctx, mut a) = setup();
    let data: V = serde_json::from_str(include_str!("../../scripts/compat/mixed_selection.json"))?;
    for op in ["C", "^A", "+b"] {
        act(&ctx, &mut a, &data["points"], op);
    }
    let before = a.doc.clone();
    let raw = super::group_clipboard_tests::copy(&ctx, &mut a, Input::Cut)
        .context("未收到混合剪切数据")?;
    let f: V = serde_json::from_str(&raw)?;
    assert_eq!(
        f["groups"],
        json!([before["groups"][0], before["groups"][2]])
    );
    assert_eq!(a.doc["groups"], json!([before["groups"][1]]));
    assert_eq!(
        a.doc["nodes"],
        json!([before["nodes"][0], before["nodes"][2]])
    );
    let at = egui::pos2(120., 210.) + a.canvas.offset;
    tick(
        &ctx,
        &mut a,
        vec![Input::PointerMoved(at), Input::Paste(raw)],
    );
    assert_eq!(a.canvas.selected, vec![2]);
    assert_eq!(a.canvas.selected_groups(), &BTreeSet::from([1, 2]));
    assert_eq!(pair(&a.doc["groups"][1]["bounding"]), [120., 210.]);
    assert_eq!(pair(&a.doc["groups"][2]["bounding"]), [480., 580.]);
    assert_eq!(pair(&a.doc["nodes"][2]["pos"]), [516., 305.]);
    a.history(false);
    a.history(false);
    assert_eq!(a.doc, before);
    Ok(())
}

/// 遍历显式指定的本地工作流。全选、移动和删除都只作用在内存副本上，
/// 以原文档的完整 JSON 检查撤销；日志只记录数量。
#[test]
fn mixed_selection_local_workflows() -> Result<()> {
    use crate::layout::groups::Motion;
    let Some(path) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let (mut files, mut graphs, mut frames, mut nodes, mut points) = (0, 0, 0, 0, 0);
    for file in std::fs::read_dir(path)? {
        let path = file?.path();
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&path)?;
        files += 1;
        for scope in std::iter::once(None).chain((0..subgraphs(&doc).len()).map(Some)) {
            let g = graph(&doc, scope);
            let count = list(&g["groups"]).len();
            if count == 0 {
                continue;
            }
            let mut a = App::new(doc.clone(), None, String::new());
            a.navigate(scope);
            let ctx = Context::default();
            for _ in 0..3 {
                tick(&ctx, &mut a, vec![]);
            }
            act(&ctx, &mut a, &V::Null, "all");
            let n = list(&g["nodes"]).len();
            let selections = a.canvas.selected_groups();
            ensure!(
                selections.len() == count && a.canvas.selected.len() == n,
                "本地全选遗漏对象"
            );
            let f = crate::clipboard::selection_items(
                &a.doc,
                scope,
                &a.canvas.selected,
                &a.canvas.points,
                selections,
            )?;
            ensure!(
                f["groups"] == g["groups"] && list(&f["nodes"]).len() == n,
                "剪贴板选区不完整"
            );
            let rects = &a.geometry.as_ref().unwrap().rects;
            let plan =
                Motion::selection(g, rects, selections, &a.canvas.selected, &a.canvas.points);
            let delta = vec2(32., -24.);
            let mut moved = g.clone();
            plan.members.translate(&mut moved, delta)?;
            for (field, key) in [("nodes", "pos"), ("groups", "bounding")] {
                for (i, item) in list(&g[field]).iter().enumerate() {
                    let pinned = crate::canvas::pinned(item)
                        || (field == "groups" && item["locked"] == true);
                    let old = Pos2::from(pair(&item[key]));
                    let expected = if pinned { old } else { old + delta };
                    ensure!(
                        pair(&moved[field][i][key]) == [expected.x, expected.y],
                        "混合选区位移错误"
                    );
                }
            }
            points += a.canvas.points.len();
            a.action(Action::Delete)?;
            ensure!(
                list(&a.g()["nodes"]).is_empty() && list(&a.g()["groups"]).is_empty(),
                "删除留下选中的对象"
            );
            a.history(false);
            ensure!(a.doc == doc, "撤销未还原原图");
            graphs += 1;
            frames += count;
            nodes += n;
        }
        ensure!(load(&path)? == doc, "本地原件已变化");
    }
    println!(
        "mixed_selection_local files={files} graphs_with_groups={graphs} groups={frames} nodes={nodes} points={points} copy=match move=match delete=match undo=match submitted=0"
    );
    Ok(())
}

/// 原版快捷键与已有别名并存。模拟系统将 Ctrl 释放与 V 的按下合并在一帧，
/// 还要检查自动重复和参数窗口输入不会切换指针工具或连续转换子图。
#[test]
fn hand_mode_shortcut_focus_and_repeat() {
    let (ctx, mut a) = setup();
    let press = |a: &mut App, key, modifiers, hold: bool| {
        // egui 用是否收到过松键来重算 repeat，必须真实地跨两帧保持按下。
        for repeat in [false, true].into_iter().take(if hold { 2 } else { 1 }) {
            tick(
                &ctx,
                a,
                vec![
                    Input::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        modifiers,
                        repeat,
                    },
                    Input::ModifiersChanged(Modifiers::NONE),
                ],
            );
        }
        tick(
            &ctx,
            a,
            vec![Input::Key {
                key,
                physical_key: None,
                pressed: false,
                modifiers,
                repeat: false,
            }],
        );
    };
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    let before = a.doc.clone();
    a.widget = Some((0, 0, Pos2::ZERO));
    press(&mut a, Key::H, Modifiers::NONE, false);
    assert!(!Canvas::hand_mode(&ctx));
    a.widget = None;
    press(&mut a, Key::H, Modifiers::NONE, false);
    assert!(Canvas::hand_mode(&ctx));
    press(&mut a, Key::V, ctrl, false);
    assert!(Canvas::hand_mode(&ctx));
    press(&mut a, Key::V, Modifiers::NONE, false);
    assert!(!Canvas::hand_mode(&ctx));
    let map = a.minimap.visible;
    press(&mut a, Key::M, Modifiers::ALT | Modifiers::SHIFT, true);
    assert_ne!(map, a.minimap.visible);
    press(&mut a, Key::N, Modifiers::NONE, false);
    assert!(a.node_library.open);
    assert_ne!(map, a.minimap.visible);
    press(&mut a, Key::N, Modifiers::NONE, false);
    assert!(!a.node_library.open);
    press(&mut a, Key::M, Modifiers::ALT | Modifiers::SHIFT, false);
    assert_eq!(map, a.minimap.visible);
    assert_eq!(a.doc, before);
    a.canvas.selected = vec![0, 1];
    press(&mut a, Key::E, ctrl | Modifiers::SHIFT, true);
    assert_eq!(subgraphs(&a.doc).len(), 1, "{}", a.status);
    assert_eq!(a.undo.len(), 1);
    a.history(false);
    assert_eq!(a.doc, before);
}

/// 将每张图的首个真实节点放在相同的屏幕位置，保证跨图、跨倍率时
/// 按下的是节点内部而非空白。只检查内存副本，禁止把参数打印到测试记录。
#[test]
fn hand_mode_local_workflows() -> Result<()> {
    let Some(path) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let (mut files, mut graphs, mut gestures) = (0, 0, 0);
    for file in std::fs::read_dir(path)? {
        let path = file?.path();
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&path)?;
        files += 1;
        for scope in std::iter::once(None).chain((0..subgraphs(&doc).len()).map(Some)) {
            if list(&graph(&doc, scope)["nodes"]).is_empty() {
                continue;
            }
            let mut a = App::new(doc.clone(), None, String::new());
            a.navigate(scope);
            let ctx = Context::default();
            for _ in 0..3 {
                tick(&ctx, &mut a, vec![]);
            }
            act(&ctx, &mut a, &V::Null, "h");
            ensure!(Canvas::hand_mode(&ctx), "手形工具未启用");
            let center = a.geometry.as_ref().unwrap().rects[0].center();
            for zoom in [0.5, 1., 1.75] {
                let start = egui::pos2(600., 390.);
                a.canvas.fit = false;
                a.canvas.zoom = zoom;
                a.canvas.offset = start - center * zoom;
                tick(&ctx, &mut a, vec![]);
                let old = a.canvas.offset;
                let delta = vec2(40., 32.);
                super::tests::gesture(&ctx, &mut a, start, start + delta);
                ensure!(
                    (a.canvas.offset - old - delta).length() < 0.01,
                    "平移偏移不一致"
                );
                ensure!(
                    a.doc == doc
                        && a.undo.is_empty()
                        && a.redo.is_empty()
                        && a.canvas.selected.is_empty(),
                    "手形拖动改变了文档、历史或选区"
                );
                gestures += 1;
            }
            graphs += 1;
        }
        ensure!(load(&path)? == doc, "工作流原件发生变化");
    }
    println!(
        "hand_local files={files} graphs={graphs} gestures={gestures} unchanged=true submitted=0"
    );
    Ok(())
}
