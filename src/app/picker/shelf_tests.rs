//! 同一批原版放置操作分别检查节点 ID、相机坐标、选区和撤销。
//! 通过实际行的按下和释放触发，不直接写入待放置对象。
use super::*;
use crate::app::tests::{gesture, tick};
use egui::{Event as Input, Modifiers, PointerButton, pos2};

fn setup() -> Result<(Context, App, Pos2)> {
    let ctx = Context::default();
    let mut app = App::shelf_example(json!({
        "EmptyImage":{"category":"image","display_name":"Empty Image","name":"EmptyImage",
            "input":{"required":{"width":["INT",{"default":512}]}},"output":["IMAGE"]},
        "EmptyImageTools":{"category":"image_tools","name":"EmptyImageTools","input":{"required":{}},"output":["IMAGE"]},
        "DisabledDebug":{"category":"image/advanced","dev_only":true,"input":{"required":{}}}
    }))?;
    for _ in 0..4 {
        tick(&ctx, &mut app, vec![]);
    }
    let row = app.node_library.example_hit.context("未显示 EmptyImage")?;
    Ok((ctx, app, row))
}

#[test]
fn shelf_original_positions() -> Result<()> {
    let fixture: V =
        serde_json::from_str(include_str!("../../../scripts/compat/node_library.json"))?;
    let point = Pos2::from(pair(&fixture["point"]));
    ensure!(
        fixture["cases"][0]["redo"][0]["selected"] == false,
        "缺少原版重做对照"
    );
    let mut count = 0;
    for item in list(&fixture["cases"]) {
        let (ctx, mut app, row) = setup()?;
        let doc = app.doc.clone();
        app.canvas.zoom = num(&item["scale"]);
        app.canvas.offset = egui::Vec2::from(pair(&item["offset"])) * app.canvas.zoom;
        tick(&ctx, &mut app, vec![]);
        match text(&item["kind"]) {
            "click" | "cancel" => {
                gesture(&ctx, &mut app, row, row);
                ensure!(
                    app.placing_node() && app.doc == doc && app.undo.is_empty(),
                    "点选条目过早修改文档"
                );
                tick(&ctx, &mut app, vec![Input::PointerMoved(point)]);
                if item["kind"] == "cancel" {
                    tick(
                        &ctx,
                        &mut app,
                        vec![Input::Key {
                            key: Key::Escape,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: Modifiers::NONE,
                        }],
                    );
                    ensure!(!app.placing_node(), "Esc 未取消临时节点");
                }
                gesture(&ctx, &mut app, point, point);
            }
            "drag" => gesture(&ctx, &mut app, row, point),
            _ => anyhow::bail!("样例缺少对应手势"),
        }
        let n = list(&doc["nodes"]).len();
        let expected = list(&item["nodes"]);
        ensure!(
            !app.placing_node() && list(&app.doc["nodes"]).len() == n + expected.len(),
            "新增数不匹配 {item}"
        );
        if let Some(node) = expected.first() {
            let added = &app.doc["nodes"][n];
            ensure!(
                added["type"] == node["type"]
                    && pair(&added["pos"]) == pair(&node["pos"])
                    && node["selected"] == true
                    && app.canvas.selected == [n]
                    && app.undo.len() == 1,
                "位置或选区不同 {item}"
            );
            ensure!(
                added["widgets_values"][0] == 512 && app.doc["links"] == doc["links"],
                "默认参数或原连线已改变"
            );
            let result = app.doc.clone();
            app.history(false);
            ensure!(app.doc == doc, "撤销未恢复");
            app.history(true);
            ensure!(app.doc == result, "重做未恢复");
            if item.get("redo").is_some() {
                let restored = &item["redo"][0];
                ensure!(
                    item["undo"] == json!([])
                        && restored["type"] == node["type"]
                        && restored["pos"] == node["pos"]
                        && restored["selected"] == app.canvas.selected.contains(&n),
                    "重做后与原版选区不一致"
                );
            }
        } else {
            ensure!(app.doc == doc && app.undo.is_empty(), "取消后有意外修改");
        }
        count += 1;
    }
    println!(
        "shelf_reference cases={count} type=match position=match selected=match undo=match redo=match submitted=0"
    );
    Ok(())
}

/// 选区已存在时取消悬浮节点，长按取消键也不能误删。松开再按才是独立命令。
#[test]
fn shelf_cancel_keys_keep_previous_selection() -> Result<()> {
    for key in [Key::Delete, Key::Backspace, Key::Escape] {
        let (ctx, mut app, row) = setup()?;
        app.canvas.selected = vec![0];
        let before = app.doc.clone();
        gesture(&ctx, &mut app, row, row);
        assert!(app.placing_node() && app.canvas.selected == [0]);
        let key_event = |pressed| Input::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        // egui 根据跨帧按键状态自动标记 repeat。
        for pressed in [true, true, false] {
            tick(&ctx, &mut app, vec![key_event(pressed)]);
            assert!(!app.placing_node(), "{key:?}");
            assert_eq!(app.canvas.selected, [0], "{key:?}");
            assert!(app.undo.is_empty() && app.doc == before);
        }
        tick(&ctx, &mut app, vec![key_event(true)]);
        if key == Key::Escape {
            assert!(app.canvas.selected.is_empty() && app.doc == before);
        } else {
            assert_eq!(app.undo.len(), 1);
            assert_eq!(
                list(&app.doc["nodes"]).len() + 1,
                list(&before["nodes"]).len()
            );
            app.history(false);
            assert_eq!(app.doc, before);
        }
    }
    Ok(())
}

#[test]
fn shelf_refresh_focus_scope_and_drop_guards() -> Result<()> {
    let (ctx, mut app, row) = setup()?;
    let doc = app.doc.clone();
    gesture(&ctx, &mut app, row, row);
    ensure!(app.placing_node(), "未进入放置");
    app.node_library.refresh();
    ensure!(!app.placing_node(), "目录刷新后仍能提交旧索引");
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    gesture(&ctx, &mut app, row, pos2(40., 48.));
    ensure!(!app.placing_node() && app.doc == doc, "拖出画布后未取消");
    app.minimap.visible = true;
    tick(&ctx, &mut app, vec![]);
    let target = app.canvas.viewport.right_bottom() - vec2(90., 80.);
    ensure!(
        app.minimap.covers(app.canvas.viewport, target),
        "未命中小地图"
    );
    gesture(&ctx, &mut app, row, target);
    ensure!(
        app.doc == doc && !app.placing_node(),
        "落入小地图不应建节点"
    );
    gesture(&ctx, &mut app, row, row);
    app.navigate(None);
    ensure!(!app.placing_node() && app.doc == doc, "导航保留了旧放置");
    tick(&ctx, &mut app, vec![]);
    gesture(&ctx, &mut app, row, row);
    ensure!(app.placing_node(), "未能再次选中节点");
    tick(
        &ctx,
        &mut app,
        vec![Input::PointerButton {
            pos: pos2(840., 480.),
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
    );
    ensure!(
        !app.placing_node() && app.doc == doc && app.undo.is_empty(),
        "右键取消失败"
    );
    Ok(())
}

#[test]
fn shelf_categories_filter_and_session_favorites() -> Result<()> {
    let (ctx, mut app, _) = setup()?;
    let shelf = &mut app.node_library;
    shelf.picker.query.clear();
    shelf.rebuild();
    ensure!(
        shelf
            .rows
            .iter()
            .any(|row| matches!(row,Row::Category(name,1) if name=="image")),
        "分类计数包含隐藏节点或相似前缀"
    );
    shelf.picker.filters.category = "image".into();
    shelf.rebuild();
    ensure!(shelf.rows.len() == 1, "分类越界");
    shelf.change_stars(BTreeSet::from(["EmptyImage".into()]));
    shelf.only_favorites = true;
    shelf.picker.filters.category.clear();
    shelf.hide();
    app.toggle_nodes();
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    ensure!(
        app.node_library.rows.len() == 1 && app.node_library.example_hit.is_some(),
        "折叠后收藏或筛选丢失"
    );
    ensure!(
        app.undo.is_empty() && app.doc == app.saved,
        "浏览节点库修改文档"
    );
    Ok(())
}

/// 在每个实际主图和子图的内存副本上放入独立节点。检查坐标、已有连线和
/// 跨作用域的撤销恢复，不能只验证能打开目录。测试不向回放日志写文件名。
#[test]
fn shelf_local_documents() -> Result<()> {
    let Some(path) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let Some(catalog) = std::env::var_os("BETTER_CUI_BRANCH_CATALOG") else {
        return Ok(());
    };
    let info = crate::compat::read_catalog(std::path::Path::new(&catalog))?;
    let mut app = App::shelf_example(info)?;
    let ctx = Context::default();
    let (mut files, mut graphs, mut links) = (0, 0, 0);
    for entry in std::fs::read_dir(path)? {
        let path = entry?.path();
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&path)?;
        files += 1;
        app.add_document(doc.clone(), None);
        for scope in std::iter::once(None).chain((0..subgraphs(&doc).len()).map(Some)) {
            app.navigate(scope);
            for _ in 0..3 {
                tick(&ctx, &mut app, vec![]);
            }
            let from = app
                .node_library
                .example_hit
                .context("实际节点目录缺少空图像")?;
            let target = egui::pos2(765., 450.);
            let expected = app.canvas.world(target);
            let before = app.doc.clone();
            let g = graph(&before, scope);
            let n = list(&g["nodes"]).len();
            gesture(&ctx, &mut app, from, target);
            ensure!(
                app.sub == scope
                    && app.canvas.selected == [n]
                    && list(&app.g()["nodes"]).len() == n + 1
                    && app.g()["nodes"][n]["type"] == "EmptyImage"
                    && (Pos2::from(pair(&app.g()["nodes"][n]["pos"])) - expected).length() < 0.01
                    && app.g()["links"] == g["links"],
                "建节点影响了作用域、坐标或旧连线"
            );
            let after = app.doc.clone();
            app.history(false);
            ensure!(app.doc == before, "节点库撤销未还原作用域");
            app.history(true);
            ensure!(
                app.doc == after && app.canvas.selected.is_empty(),
                "重做不符合原版"
            );
            app.history(false);
            graphs += 1;
            links += list(&g["links"]).len();
        }
        ensure!(load(&path)? == doc, "工作流原件改变");
    }
    println!(
        "shelf_local files={files} graphs={graphs} links={links} undo=match redo=match submitted=0"
    );
    Ok(())
}

// 取实际渲染出的字形中心，覆盖按钮的布局与命中，不假定 DPI 或侧栏宽度。
pub(in crate::app::picker) fn shelf_button(
    ctx: &Context,
    app: &mut App,
    name: &str,
) -> Result<Pos2> {
    let frame = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            ..Default::default()
        },
        |ui| app.ui(ui),
    );
    frame
        .shapes
        .iter()
        .find_map(|s| {
            if let egui::Shape::Text(t) = &s.shape
                && t.pos.x < 540.
                && t.galley.text().trim() == name
            {
                Some(t.pos + t.galley.size() * 0.5)
            } else {
                None
            }
        })
        .with_context(|| format!("未找到按钮 {name}"))
}

fn hit(ctx: &Context, app: &mut App, name: &str) -> Result<()> {
    let at = shelf_button(ctx, app, name)?;
    gesture(ctx, app, at, at);
    Ok(())
}

#[test]
fn shelf_nested_stars() -> Result<()> {
    let (ctx, mut app, _) = setup()?;
    let doc = app.doc.clone();
    let shelf = &mut app.node_library;
    shelf.search_for("");
    shelf.change_stars(
        [
            "分镜/",
            "分镜/灯光/EmptyImage",
            "分镜/EmptyImage",
            "分镜2/Unknown",
            "EmptyImage",
        ]
        .map(String::from)
        .into(),
    );
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    hit(&ctx, &mut app, "已收藏")?;
    hit(&ctx, &mut app, "›   分镜")?;
    ensure!(
        app.node_library.stars.folder == "分镜/" && app.node_library.rows.len() == 2,
        "收藏路径未分级"
    );
    hit(&ctx, &mut app, "›   灯光")?;
    hit(&ctx, &mut app, "★")?;
    let shelf = &mut app.node_library;
    ensure!(
        shelf.favorites.len() == 4 && !shelf.favorites.contains("分镜/灯光/EmptyImage"),
        "误删其他同名收藏"
    );
    shelf.search_for("EmptyImage");
    shelf.stars.folder.clear();
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    ensure!(app.node_library.rows.len() == 2, "搜索遗漏子目录");
    let row = app.node_library.example_hit.context("收藏不可拖入")?;
    gesture(&ctx, &mut app, row, pos2(920., 490.));
    ensure!(
        app.undo.len() == 1
            && app.doc != doc
            && app.doc["nodes"].as_array().unwrap().last().unwrap()["type"] == "EmptyImage",
        "收藏行未创建节点"
    );
    Ok(())
}

/// 专用临时服务。运行前核对每轮随机用户和标记，避免误写普通 ComfyUI。
#[test]
#[ignore = "由 scripts/compat/node_stars.py 在临时多用户服务中运行"]
fn shelf_server_stars() -> Result<()> {
    let Some(id) = std::env::var("BETTER_CUI_STARS_USER").ok() else {
        return Ok(());
    };
    ensure!(id.starts_with("shelf_") && id.len() == 38, "非隔离服务");
    let server = "http://127.0.0.1:18199";
    let first = library::Profile {
        id: id.clone(),
        name: "镜头组".into(),
    };
    let second = library::Profile {
        id: format!("{id}_b"),
        name: "原画组".into(),
    };
    ensure!(
        library::node_stars(server, &first, None)?
            .rows
            .contains(&format!("{id}/"))
            && library::node_stars(server, &second, None)?.rows == ["OtherType"],
        "未识别测试账号"
    );
    let (ctx, mut app, _) = setup()?;
    app.base = server.into();
    app.reconnect = None;
    app.library.profile = first.clone();
    let wait = |app: &mut App| -> Result<()> {
        for _ in 0..400 {
            tick(&ctx, app, vec![]);
            if app.node_library.stars.pending.is_none() {
                tick(&ctx, app, vec![]);
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        anyhow::bail!("等候收藏超时")
    };
    wait(&mut app)?;
    ensure!(
        app.node_library.stars.enabled(),
        "{:?}",
        app.node_library.stars.error
    );
    let loaded = app.node_library.favorites.clone();
    hit(&ctx, &mut app, "☆")?;
    wait(&mut app)?;
    ensure!(
        app.node_library.favorites.contains("EmptyImage"),
        "新增失败 {:?}",
        app.node_library.stars.error
    );
    let old = app.node_library.stars.snapshot.clone();
    let mut concurrent = old.clone();
    let extra = ["其他窗口/", "其他窗口/子级/Unknown", "其他窗口2/Unknown"];
    concurrent.rows.extend(extra.map(String::from));
    let mut other = app.node_library.favorites.clone();
    other.extend(extra.map(String::from));
    library::node_stars(server, &first, Some((old, concurrent.clone())))?;
    hit(&ctx, &mut app, "★")?;
    wait(&mut app)?;
    ensure!(
        app.node_library.stars.error.is_some()
            && library::node_stars(server, &first, None)? == concurrent,
        "覆盖其他窗口改动"
    );
    hit(&ctx, &mut app, "刷新收藏")?;
    wait(&mut app)?;
    hit(&ctx, &mut app, "★")?;
    wait(&mut app)?;
    other.remove("EmptyImage");
    ensure!(
        app.node_library.favorites == other && loaded.is_subset(&other),
        "刷新重试失败"
    );
    // 在界面创建二级分类，选择右键菜单，确认写入的是路径而非另一份根收藏。
    hit(&ctx, &mut app, "已收藏")?;
    hit(&ctx, &mut app, "清空搜索")?;
    hit(&ctx, &mut app, "›   分镜")?;
    hit(&ctx, &mut app, "新建文件夹")?;
    hit(&ctx, &mut app, "文件夹名")?;
    tick(&ctx, &mut app, vec![Input::Text("补光".into())]);
    hit(&ctx, &mut app, "创建")?;
    wait(&mut app)?;
    other.insert("分镜/补光/".into());
    ensure!(app.node_library.favorites == other, "未创建子目录");
    hit(&ctx, &mut app, "全部节点")?;
    app.node_library.search_for("EmptyImage");
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    let star = shelf_button(&ctx, &mut app, "☆")?;
    for pressed in [true, false] {
        tick(
            &ctx,
            &mut app,
            vec![
                Input::PointerMoved(star),
                Input::PointerButton {
                    pos: star,
                    button: PointerButton::Secondary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
    for _ in 0..4 {
        tick(&ctx, &mut app, vec![]);
    }
    hit(&ctx, &mut app, "分镜/补光/")?;
    wait(&mut app)?;
    other.insert("分镜/补光/EmptyImage".into());
    ensure!(app.node_library.favorites == other, "右键收藏未写入");
    // 经过真实右键菜单和编辑器，取消一次删除再确认，最后让原版浏览器重新打开。
    hit(&ctx, &mut app, "已收藏")?;
    hit(&ctx, &mut app, "清空搜索")?;
    hit(&ctx, &mut app, "← 上级")?;
    folder_menu(&ctx, &mut app, "分镜", "自定义外观")?;
    let at = app
        .node_library
        .stars
        .edit
        .as_ref()
        .context("外观未打开")?
        .targets[2]
        .context("缺少星形")?;
    gesture(&ctx, &mut app, at, at);
    hit(&ctx, &mut app, "绿色")?;
    hit(&ctx, &mut app, "保存外观")?;
    wait(&mut app)?;
    ensure!(
        app.node_library.stars.snapshot.styles["分镜/"]["icon"] == "pi-star",
        "外观未保存"
    );
    folder_menu(&ctx, &mut app, "分镜", "重命名")?;
    hit(&ctx, &mut app, "分镜")?;
    tick(
        &ctx,
        &mut app,
        vec![
            Input::Key {
                key: Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::CTRL | Modifiers::COMMAND,
            },
            Input::Text("镜头".into()),
        ],
    );
    hit(&ctx, &mut app, "确认改名")?;
    wait(&mut app)?;
    other = other
        .into_iter()
        .map(|s| s.replacen("分镜/", "镜头/", 1))
        .collect();
    ensure!(
        app.node_library.favorites == other
            && app.node_library.stars.snapshot.styles["镜头/"]["color"] == "#28a745",
        "改名丢失样式或收藏"
    );
    folder_menu(&ctx, &mut app, "其他窗口", "删除文件夹")?;
    hit(&ctx, &mut app, "取消")?;
    ensure!(
        app.node_library.favorites == other && !app.node_library.writing(),
        "取消删除不应写入"
    );
    folder_menu(&ctx, &mut app, "其他窗口", "删除文件夹")?;
    hit(&ctx, &mut app, "确认删除")?;
    wait(&mut app)?;
    other.retain(|s| !s.starts_with("其他窗口/"));
    ensure!(app.node_library.favorites == other, "目录删除失败");
    println!("folder_ui style=match rename=match cancel=ok delete=match");
    app.node_library.stars.request(None);
    app.library.profile = second;
    wait(&mut app)?;
    ensure!(
        app.node_library.favorites == BTreeSet::from(["OtherType".into()]),
        "读取串号"
    );
    app.library.profile = first;
    wait(&mut app)?;
    ensure!(
        app.node_library.favorites == other && app.doc == app.saved && app.undo.is_empty(),
        "收藏污染历史"
    );
    ensure!(
        library::node_stars(server, &library::Profile::default(), None).is_err(),
        "回落默认账号"
    );
    println!(
        "shelf_server_stars add=ok remove=ok refresh=ok conflict=protected profiles=isolated nested_menu=ok submitted=0"
    );
    Ok(())
}

fn folder_menu(ctx: &Context, app: &mut App, folder: &str, action: &str) -> Result<()> {
    let pos = shelf_button(ctx, app, &format!("›   {folder}"))?;
    for pressed in [true, false] {
        tick(
            ctx,
            app,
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
    for _ in 0..4 {
        tick(ctx, app, vec![]);
    }
    hit(ctx, app, action)?;
    tick(ctx, app, vec![]);
    Ok(())
}

#[test]
fn shelf_folder_button_and_cancel() -> Result<()> {
    let (ctx, mut app, _) = setup()?;
    app.node_library.search_for("");
    app.node_library
        .change_stars(["分镜/", "分镜/EmptyImage"].map(String::from).into());
    for _ in 0..4 {
        tick(&ctx, &mut app, vec![]);
    }
    hit(&ctx, &mut app, "已收藏")?;
    hit(&ctx, &mut app, "…")?;
    for _ in 0..4 {
        tick(&ctx, &mut app, vec![]);
    }
    hit(&ctx, &mut app, "删除文件夹")?;
    ensure!(app.node_library.stars.edit.is_some(), "菜单未打开");
    hit(&ctx, &mut app, "取消")?;
    ensure!(
        app.node_library.stars.edit.is_none()
            && app.node_library.favorites.len() == 2
            && app.doc == app.saved
            && app.undo.is_empty(),
        "取消修改了工作流或目录"
    );
    Ok(())
}
