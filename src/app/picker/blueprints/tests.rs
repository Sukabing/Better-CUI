//! 蓝图使用真实目录做结构验证。用户文档始终只改内存副本，网络读写用临时账号。
use super::*;
use crate::app::tests::{gesture, tick};
use egui::{Context, pos2};

fn sample() -> Result<App> {
    let mut app = App::new(
        parse(include_str!("../../../../examples/routed-subgraph.json"))?,
        None,
        String::new(),
    );
    app.canvas.selected = vec![4];
    app.reconnect = Some(String::new());
    Ok(app)
}

fn candidate(doc: V) -> Result<Entry> {
    let mut bp = Library::default();
    let (key, b) = Blueprint::read(client::Source {
        key: "测试".into(),
        name: "测试".into(),
        doc,
        info: V::Null,
        user: true,
    })?;
    bp.items.insert(key, b);
    let mut p = Picker::default();
    p.index_all(&V::Null, &Default::default(), &bp);
    p.entries
        .unwrap()
        .into_iter()
        .find(|e| e.blueprint.is_some())
        .context("未找到蓝图")
}

/// 分类菜单与搜索的落点、选区和换线规则不同，但都要能一次撤销蓝图定义。
#[test]
fn blueprint_from_release_menu() -> Result<()> {
    let mut app = sample()?;
    let before = app.doc.clone();
    let entry = candidate(extract(&app)?)?;
    let old = (Some(4), 0);
    let id = input_link(app.g(), old).clone();
    ensure!(!id.is_null(), "示例输入应已接线");
    app.place_entry(
        &entry,
        pos2(420., 150.),
        Some((LinkStart::MoveInput(old), 0)),
        false,
    )?;
    verify_links(app.g())?;
    assert_eq!(app.canvas.selected, [4]);
    assert!(input_link(app.g(), old).is_null());
    let new = input_link(app.g(), (Some(5), 0));
    assert!(!new.is_null() && *new != id);
    assert_eq!(subgraphs(&app.doc).len(), 2);
    assert_eq!(app.undo.len(), 1);
    app.history(false);
    assert_eq!(app.doc, before);
    Ok(())
}

#[test]
fn blueprint_detach_and_wire() -> Result<()> {
    let mut app = sample()?;
    let before = app.doc.clone();
    let mut data = extract(&app)?;
    verify_links(&data)?;
    data["extra"] = json!({"BlueprintDescription":"合成","BlueprintSearchAliases":["alpha blend"]});
    let entry = candidate(data)?;
    ensure!(
        entry.info.aliases == ["alpha blend"] && entry.description(&V::Null) == "合成",
        "搜索信息未保留"
    );
    let link = LinkStart::Output((Some(2), 0));
    app.insert_entry(&entry, pos2(420., 150.), Some((link, 0)))?;
    verify_links(app.g())?;
    ensure!(
        app.undo.len() == 1
            && !app.g()["nodes"][5]["inputs"][0]["link"].is_null()
            && subgraphs(&app.doc).len() == 2,
        "接线不完整"
    );
    app.insert_entry(&entry, pos2(550., 320.), None)?;
    ensure!(
        app.g()["nodes"][6]["type"] != app.g()["nodes"][5]["type"]
            && subgraphs(&app.doc).len() == 3,
        "实例复用定义"
    );
    for g in subgraphs(&app.doc) {
        verify_links(g)?;
    }
    app.history(false);
    app.history(false);
    ensure!(app.doc == before, "撤销未恢复原文档");
    let mut bad = extract(&sample()?)?;
    bad["definitions"]["subgraphs"][0]["nodes"][0]["type"] = bad["nodes"][0]["type"].clone();
    ensure!(
        app.insert_entry(&candidate(bad)?, pos2(1., 1.), None)
            .is_err()
            && app.doc == before
            && app.undo.is_empty(),
        "循环引用污染历史"
    );
    Ok(())
}

/// 混合旧表中，辅助控件仍占用一个旧下标。第二次公开端口时故意交换顺序，
/// 验证零值不会被内部默认值或前一项覆盖。错误输入必须保持原图不变。
#[test]
fn blueprint_mixed_proxy_order() -> Result<()> {
    let data = extract(&sample()?)?;
    let mut root = subgraphs(&data)[0].clone();
    let mut host = data["nodes"][0].clone();
    host["properties"]["proxyWidgets"] = json!([["4", "left"]]);
    host["widgets_values"] = json!([20]);
    crate::subgraph::proxy::prepare_blueprint(&mut root, &mut host)?;
    let named = host["widgets_values_named"].take();
    ensure!(named["left"] == 20, "首次公开输入失败");
    host["properties"]["proxyWidgets"] = json!([
        ["4", "top"],
        ["4", "control_after_generate"],
        ["-1", "left"]
    ]);
    host["widgets_values"] = json!([0, null, 7]);
    crate::subgraph::proxy::prepare_blueprint(&mut root, &mut host)?;
    verify_links(&root)?;
    ensure!(
        host["widgets_values"] == json!([7, 0])
            && host["inputs"][4]["name"] == "top"
            && host["properties"]["proxyWidgets"].is_null(),
        "旧表顺序错位"
    );
    host["properties"]["proxyWidgets"] = json!([["4", "right"], ["4", "unknown"]]);
    let original = (root.clone(), host.clone());
    ensure!(
        crate::subgraph::proxy::prepare_blueprint(&mut root, &mut host).is_err()
            && (root, host) == original,
        "部分失败污染了蓝图"
    );
    Ok(())
}

#[test]
fn blueprint_installed_documents() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_BLUEPRINTS") else {
        return Ok(());
    };
    let mut app = sample()?;
    if let Some(path) = std::env::var_os("BETTER_CUI_BRANCH_CATALOG") {
        app.catalog = crate::compat::read_catalog(std::path::Path::new(&path))?;
    }
    let before = app.doc.clone();
    let (mut files, mut nested, mut defs, mut edges) = (0, 0, 0, 0);
    let mut failures = vec![];
    let mut warnings = 0;
    for file in std::fs::read_dir(dir)? {
        let path = file?.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let doc = load(&path)?;
        let count = subgraphs(&doc).len();
        let entry = candidate(doc)?;
        let bp = entry.blueprint.as_ref().unwrap();
        warnings += usize::from(bp.warning);
        if let Some(reason) = &bp.legacy {
            println!("legacy_blueprint {:?} {reason}", path.file_name());
        }
        if let Err(e) = app.insert_entry(&entry, pos2(231., 427.), None) {
            failures.push(format!(
                "{} {e}",
                path.file_name().unwrap().to_string_lossy()
            ));
            continue;
        }
        let added = &subgraphs(&app.doc)[subgraphs(&before).len()..];
        for definition in added {
            verify_links(definition)?;
            edges += list(&definition["links"]).len();
        }
        ensure!(
            app.g()["links"] == before["links"]
                && app.canvas.selected == [5]
                && pair(&app.g()["nodes"][5]["pos"]) == [231., 427.],
            "原图或坐标变化"
        );
        files += 1;
        nested += usize::from(count > 1);
        defs += added.len();
        let after = app.doc.clone();
        app.history(false);
        ensure!(app.doc == before, "撤销不一致");
        app.history(true);
        ensure!(app.doc == after, "重做不一致");
        app.history(false);
    }
    println!(
        "blueprint_installed files={files} nested={nested} definitions={defs} links={edges} warnings={warnings} failed={} submitted=0",
        failures.len()
    );
    ensure!(failures.is_empty(), "{failures:?}");
    Ok(())
}

#[test]
fn blueprint_local_graphs() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let mut app = sample()?;
    let entry = candidate(extract(&app)?)?;
    let (mut files, mut graphs, mut links) = (0, 0, 0);
    for file in std::fs::read_dir(dir)? {
        let path = file?.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let doc = load(&path)?;
        files += 1;
        app.add_document(doc.clone(), None);
        for scope in std::iter::once(None).chain((0..subgraphs(&doc).len()).map(Some)) {
            app.navigate(scope);
            let before = app.doc.clone();
            let old = graph(&before, scope);
            app.insert_entry(&entry, pos2(400., 220.), None)?;
            verify_links(subgraphs(&app.doc).last().unwrap())?;
            ensure!(
                app.g()["links"] == old["links"]
                    && app.sub == scope
                    && list(&app.g()["nodes"]).len() == list(&old["nodes"]).len() + 1,
                "放置破坏原件"
            );
            let after = app.doc.clone();
            app.history(false);
            ensure!(app.doc == before, "撤销未还原原件");
            app.history(true);
            ensure!(app.doc == after, "重做不一致");
            app.history(false);
            graphs += 1;
            links += list(&old["links"]).len();
        }
    }
    println!(
        "blueprint_local files={files} graphs={graphs} old_links={links} undo=match redo=match submitted=0"
    );
    Ok(())
}

/// 同一画布导入嵌套子图时，原版会重排冲突的 UUID、节点号和边号。
/// 在每个定义内按节点类型和位置定位，保留端口号、方向和重复次数。
fn signatures(fragment: &V) -> Result<Vec<String>> {
    let defs = list(&fragment["subgraphs"]);
    let mut rows = Vec::new();
    for g in defs {
        let scope = if g["id"] == fragment["nodes"][0]["type"] {
            "<root>"
        } else {
            text(&g["name"])
        };
        let endpoint = |id: &V| -> Result<V> {
            if *id == g["inputNode"]["id"] {
                return Ok(json!("in"));
            }
            if *id == g["outputNode"]["id"] {
                return Ok(json!("out"));
            }
            let n = list(&g["nodes"])
                .iter()
                .find(|n| n["id"] == *id)
                .context("缺少端点")?;
            let ty = defs
                .iter()
                .find(|d| d["id"] == n["type"])
                .map_or(&n["type"], |d| &d["name"]);
            Ok(json!([ty, pair(&n["pos"])]))
        };
        for e in list(&g["links"]) {
            rows.push(
                json!([
                    scope,
                    endpoint(slot(e, 1))?,
                    slot(e, 2),
                    endpoint(slot(e, 3))?,
                    slot(e, 4)
                ])
                .to_string(),
            );
        }
    }
    rows.sort();
    Ok(rows)
}

/// 必须是脚本启动的临时服务。先验证随机用户和原版写入的专属蓝图，再触发保存。
#[test]
#[ignore = "由 scripts/compat/blueprints.py 创建临时多用户环境"]
fn blueprint_server() -> Result<()> {
    let Ok(id) = std::env::var("BETTER_CUI_BLUEPRINT_USER") else {
        return Ok(());
    };
    ensure!(id.starts_with("shelf_") && id.len() == 38, "测试账号无效");
    let base = "http://127.0.0.1:18199";
    let user = Profile {
        id: id.clone(),
        name: "镜头组".into(),
    };
    let data = Batch::fetch(base, &user)?;
    // 对照原版实际放置后的副本，不能直接拿磁盘中的旧格式当期望结果。
    if let Some(path) = std::env::var_os("BETTER_CUI_BLUEPRINT_EDGES") {
        let reference: V = serde_json::from_slice(&std::fs::read(path)?)?;
        let cases = reference.as_object().context("原版连线记录无效")?;
        ensure!(cases.len() == 7, "缺少原版连线记录");
        let mut total = 0;
        let mut values = 0;
        for (name, expected) in cases {
            let bp = data
                .items
                .values()
                .find(|bp| bp.meta["display_name"] == *name)
                .context("原版蓝图未注册")?;
            let actual = signatures(&bp.fragment)?;
            // 旧表同时含 -1 和内部控件时，顺序可能随迁移变化。
            // 只比较原版确实提升了种子/文本端口的四份蓝图。
            let node = &expected["nodes"][0];
            if matches!(
                name.as_str(),
                "Depth to Video (ltx 2.0)"
                    | "Image Inpainting (Qwen-image)"
                    | "Image Outpainting (Qwen-Image)"
                    | "Image Upscale(Z-image-Turbo)"
            ) {
                ensure!(bp.legacy.is_none(), "{name} 未能转换控件 {:?}", bp.legacy);
                ensure!(
                    bp.fragment["nodes"][0]["widgets_values"] == node["widgets_values"],
                    "{name} 控件值不一致"
                );
                values += 1;
            }
            let expected = signatures(expected)?;
            total += actual.len();
            ensure!(
                actual == expected,
                "{name} 连线差异，Rust {} 条，原版 {} 条，首个差异 {:?}",
                actual.len(),
                expected.len(),
                actual.iter().zip(&expected).find(|(a, b)| a != b)
            );
        }
        ensure!(values == 4, "缺少控件转换样本");
        println!("blueprint_edges cases=7 links={total} endpoints=exact promoted_values={values}");
    }
    let original = format!("SubgraphBlueprint.{id}");
    ensure!(
        data.items.contains_key(&original) && data.errors.is_empty(),
        "未找到原版蓝图 {:?}",
        data.errors
    );
    let mut app = sample()?;
    let before = app.doc.clone();
    let raw = extract(&app)?;
    let name = "合成 A+#1";
    client::publish(base, &user, name, &raw)?;
    ensure!(
        client::publish(base, &user, name, &raw).is_err(),
        "重名未阻止"
    );
    let other = Profile {
        id: format!("{id}_b"),
        name: "原画组".into(),
    };
    let separate = Batch::fetch(base, &other)?;
    ensure!(
        !separate.items.contains_key(&original)
            && !separate
                .items
                .contains_key(&format!("SubgraphBlueprint.{name}")),
        "账号串读"
    );
    let mut batch = Batch::fetch(base, &user)?;
    ensure!(
        batch.errors.is_empty() && batch.items.len() == data.items.len() + 1,
        "未重新读取新蓝图"
    );
    let ctx = Context::default();
    app.node_library.blueprints.items = std::mem::take(&mut batch.items);
    app.toggle_nodes();
    // 搜索框和结果行都绘制文字，使用短查询才能单独定位结果行。
    app.node_library.search_for(id.trim_start_matches("shelf_"));
    for _ in 0..4 {
        tick(&ctx, &mut app, vec![]);
    }
    let row = super::super::shelf::tests::shelf_button(&ctx, &mut app, &id)?;
    gesture(&ctx, &mut app, row, pos2(880., 450.));
    ensure!(
        app.canvas.selected == [5] && app.doc["nodes"][5]["title"] == id,
        "原版蓝图拖放失败，状态 {}，选区 {:?}，命中 {row:?}",
        app.status,
        app.canvas.selected
    );
    verify_links(subgraphs(&app.doc).last().unwrap())?;
    app.history(false);
    ensure!(app.doc == before, "原版蓝图撤销失败");
    println!(
        "blueprint_server global={} original_drag=ok rust_publish=ok duplicate=blocked users=isolated submitted=0",
        separate.items.len()
    );
    Ok(())
}

/// 使用真正的拖线搜索器。加载本地 JSON 后，从图像输出只应匹配两个图像输入，
/// 不能把第一个 MASK 端口当成默认目标，断开或失败时保留旧文档。
#[test]
fn blueprint_offline_picker() -> Result<()> {
    let mut app = sample()?;
    let initial = app.doc.clone();
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("局部合成.json");
    let mut doc = extract(&app)?;
    doc["extra"] = json!({"BlueprintSearchAliases":["blendmask"]});
    save(&doc, &file)?;
    app.node_library.blueprints.import(&file)?;
    let mut picker = Picker {
        source: Some(Source::new(app.g(), LinkStart::Output((Some(0), 0)))?),
        query: "blendmask".into(),
        at: pos2(360., 460.),
        ..Default::default()
    };
    picker.filters.expanded = true;
    picker.index_all(
        &app.catalog,
        &app.search_weights,
        &app.node_library.blueprints,
    );
    let entries = picker.entries.as_ref().unwrap();
    let ports = picker
        .matches
        .iter()
        .filter(|&&i| entries[i].blueprint.is_some())
        .map(|&i| entries[i].port.unwrap())
        .collect::<BTreeSet<_>>();
    ensure!(
        ports == BTreeSet::from([1, 2]),
        "搜索结果没有按类型过滤 {ports:?}"
    );
    picker.row = picker
        .matches
        .iter()
        .position(|&i| entries[i].blueprint.is_some())
        .unwrap();
    picker.choose(&mut app)?;
    verify_links(app.g())?;
    ensure!(
        app.undo.len() == 1 && app.doc["nodes"][5]["title"] == "局部合成",
        "自动连线没有生成实例"
    );
    app.history(false);
    ensure!(
        app.doc == initial && load(&file)? == doc,
        "原图或本地蓝图被覆盖"
    );
    Ok(())
}
