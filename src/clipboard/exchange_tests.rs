//! 原版格式与本机工作流的离线往返。不写入系统剪贴板，也不发送工作流。
use super::*;
use crate::routes::Routes;
use std::{fs, path::Path};

fn blank() -> V {
    json!({"nodes":[],"links":[],"version":0.4,"groups":[],"extra":{}})
}
fn all(doc: &V) -> Result<V> {
    selection_items(
        doc,
        None,
        &(0..list(&doc["nodes"]).len()).collect::<Vec<_>>(),
        &HashSet::new(),
        &(0..list(&doc["groups"]).len()).collect(),
    )
}

fn verify(doc: &V) -> Result<()> {
    for g in std::iter::once(doc).chain(subgraphs(doc)) {
        verify_links(g)?;
        Routes::read(g)?;
    }
    Ok(())
}

#[test]
fn clipboard_definitions_are_isolated() -> Result<()> {
    let doc = parse(include_str!("../../examples/routed-subgraph.json"))?;
    let data = all(&doc)?.to_string();
    let (mut out, selected) = paste_document(&doc, None, &data, None)?;
    assert_eq!(selected.len(), list(&doc["nodes"]).len());
    assert_eq!(subgraphs(&out).len(), 2);
    let first = &subgraphs(&out)[0];
    let second = &subgraphs(&out)[1];
    assert!(first == &subgraphs(&doc)[0]);
    assert_ne!(first["id"], second["id"]);
    assert!(
        selected
            .iter()
            .any(|&i| out["nodes"][i]["type"] == second["id"])
    );
    let mut nodes = HashSet::new();
    let mut points = HashSet::new();
    for g in std::iter::once(&out).chain(subgraphs(&out)) {
        for n in list(&g["nodes"]) {
            assert!(nodes.insert(key(&n["id"])));
        }
        for id in crate::routes::point_ids(g) {
            assert!(points.insert(id));
        }
    }
    out["definitions"]["subgraphs"][1]["nodes"][0]["title"] = json!("独立中文副本");
    assert!(subgraphs(&out)[0] == subgraphs(&doc)[0]);
    verify(&out)
}

#[test]
fn clipboard_nested_instances_and_proxies() -> Result<()> {
    let doc = json!({"nodes":[{"id":1,"type":"outer"},{"id":2,"type":"outer"}],"links":[],
        "definitions":{"subgraphs":[{"id":"unused","nodes":[],"links":[]},
        {"id":"outer","nodes":[{"id":8,"type":"inner","properties":{"proxyWidgets":[["7","value"]],
        "previewExposures":[{"sourceNodeId":"7"}]}}],"links":[]},
        {"id":"inner","nodes":[{"id":7,"type":"X"}],"links":[],"widgets":[{"id":7}]}]}});
    let fragment = all(&doc)?;
    assert_eq!(list(&fragment["subgraphs"]).len(), 2);
    let (out, _) = paste_document(&blank(), None, &fragment.to_string(), None)?;
    assert_eq!(out["nodes"][0]["type"], out["nodes"][1]["type"]);
    let inner = &subgraphs(&out)[0];
    let outer = &subgraphs(&out)[1];
    let id = &inner["nodes"][0]["id"];
    assert_eq!(id, &inner["widgets"][0]["id"]);
    assert_eq!(outer["nodes"][0]["type"], inner["id"]);
    assert_eq!(
        outer["nodes"][0]["properties"]["proxyWidgets"][0][0],
        key(id)
    );
    assert_eq!(
        outer["nodes"][0]["properties"]["previewExposures"][0]["sourceNodeId"],
        key(id)
    );
    let mut cyclic = doc;
    cyclic["definitions"]["subgraphs"][2]["nodes"][0]["type"] = json!("outer");
    assert!(all(&cyclic).is_err());
    Ok(())
}

#[test]
fn clipboard_external_wires_and_malformed_data() -> Result<()> {
    let doc = parse(crate::SAMPLE)?;
    let fragment = selection(&doc, None, &[5])?;
    let html = exchange::html(&fragment)?;
    assert!(exchange::extract("普通文字").is_none());
    let raw = exchange::extract(&html.replace("data-comfy-metadata", "data-metadata")).unwrap();
    let mut f = parse(&raw)?;
    f["links"] = json!([{"id":5,"origin_id":5,"origin_slot":0,"target_id":6,"target_slot":0,"type":"IMAGE"}]);
    let (out, ids) = paste_document(&doc, None, &f.to_string(), None)?;
    assert!(out["nodes"][ids[0]]["inputs"][0]["link"].is_null());
    assert_eq!(list(&out["links"]).len(), list(&doc["links"]).len());
    assert!(paste_document(&doc, None, &doc.to_string(), None).is_err());
    f["nodes"][0]["inputs"] = json!([false]);
    assert!(paste_document(&doc, None, &f.to_string(), None).is_err());
    Ok(())
}

#[test]
fn clipboard_link_labels_and_group_offset() -> Result<()> {
    let mut doc = parse(include_str!("../../examples/states.json"))?;
    doc["extra"]["linkExtensions"] = json!([{"id":1,"label":"遮罩 🟢","hidden":true}]);
    let raw = exchange::extract(&exchange::html(&all(&doc)?)?).unwrap();
    let (out, _) = paste_document(&blank(), None, &raw, Some([100., 200.]))?;
    assert_eq!(out["extra"]["linkExtensions"][0]["label"], "遮罩 🟢");
    assert_eq!(out["extra"]["linkExtensions"][0]["hidden"], true);
    assert_eq!(list(&out["groups"]).len(), 2);
    assert_eq!(pair(&out["groups"][0]["bounding"]), [-19., -69.]);
    assert_eq!(pair(&out["groups"][1]["bounding"]), [998., 560.]);
    assert_eq!(pair(&out["nodes"][0]["pos"]), [119., 289.]);
    verify(&out)
}

#[test]
fn clipboard_browser_payloads() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_CLIP_CASES") else {
        return Ok(());
    };
    let dir = Path::new(&dir);
    for k in [
        "gradient",
        "subgraph",
        "reroutes",
        "routed-subgraph",
        "states",
    ] {
        let raw = fs::read_to_string(dir.join(format!("clip-{k}.html")))?;
        let data = exchange::extract(&raw).context("剪贴板缺少原版元数据")?;
        let (out, ids) = paste_document(&blank(), None, &data, Some([50., 100.]))?;
        verify(&out)?;
        let f = all(&out)?;
        fs::write(dir.join(format!("clip-{k}.out.html")), exchange::html(&f)?)?;
        fs::write(dir.join(format!("clip-{k}.json")), out.to_string())?;
        println!(
            "clipboard_browser case={k} nodes={} links={} defs={} groups={}",
            ids.len(),
            list(&out["links"]).len(),
            subgraphs(&out).len(),
            list(&out["groups"]).len()
        );
    }
    Ok(())
}

#[test]
fn clipboard_local_documents() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let (mut count, mut nodes, mut defs) = (0, 0, 0);
    for file in fs::read_dir(dir)? {
        let p = file?.path();
        if !p
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&p)?;
        let f = all(&doc)?;
        let raw = exchange::extract(&exchange::html(&f)?).context("剪贴板编码错误")?;
        for data in [raw, f.to_string()] {
            let (out, sel) = paste_document(&blank(), None, &data, None)?;
            verify(&out)?;
            assert_eq!(sel.len(), list(&doc["nodes"]).len());
            assert_eq!(list(&out["links"]).len(), list(&doc["links"]).len());
            assert_eq!(subgraphs(&out).len(), list(&f["subgraphs"]).len());
        }
        assert!(load(&p)? == doc);
        count += 1;
        nodes += list(&doc["nodes"]).len();
        defs += list(&f["subgraphs"]).len();
    }
    println!("clipboard_local files={count} root_nodes={nodes} defs={defs} formats=2 submitted=0");
    Ok(())
}

#[test]
fn clipboard_default_title_from_definition() {
    let mut n = json!({"type":"new-instance-id"});
    let defs = json!([{"id":"new-instance-id","name":"调色子图"}]);
    assert_eq!(instance_title(&n, list(&defs)), Some("调色子图"));
    assert!(n.get("title").is_none());
    n["title"] = json!("单独命名");
    assert!(instance_title(&n, list(&defs)).is_none());
    assert_eq!(title(&n, &V::Null), "单独命名");
}

// 两种交换格式共用相同的粘贴事务。检查原图中的目标没有被替换。
#[test]
fn clipboard_connected_mixed_and_stale() -> Result<()> {
    let doc = parse(include_str!("../../examples/gradient.json"))?;
    let fragment = selection(&doc, None, &[4, 5])?;
    assert_eq!(list(&fragment["inputLinks"]).len(), 3);
    for data in [
        fragment.to_string(),
        exchange::extract(&exchange::html(&fragment)?).unwrap(),
    ] {
        let (normal, _) = paste_document(&doc, None, &data, None)?;
        assert_eq!(list(&normal["links"]).len(), 6);
        let (out, ids, skipped) =
            paste_with_catalog(&doc, None, &data, None, &V::Null, PasteMode::WithInputs)?;
        assert_eq!((ids, skipped), (vec![6, 7], 0));
        assert_eq!(list(&out["links"]).len(), 9);
        assert_eq!(out["nodes"][4]["inputs"], doc["nodes"][4]["inputs"]);
        assert_eq!(slot(&out["links"][5], 1), &out["nodes"][6]["id"]);
        verify(&out)?;
        let (fresh, _, skipped) =
            paste_with_catalog(&blank(), None, &data, None, &V::Null, PasteMode::WithInputs)?;
        assert_eq!((list(&fresh["links"]).len(), skipped), (1, 3));
        verify(&fresh)?;
    }
    let mut f = fragment;
    f["inputLinks"][0]["origin_id"] = json!(3);
    let (out, _, skipped) = paste_with_catalog(
        &doc,
        None,
        &f.to_string(),
        None,
        &V::Null,
        PasteMode::WithInputs,
    )?;
    assert_eq!(skipped, 1);
    assert!(out["nodes"][6]["inputs"][0]["link"].is_null());
    // 重复占用同一个输入端时整笔粘贴失败。
    f["inputLinks"][0] = f["inputLinks"][1].clone();
    assert!(
        paste_with_catalog(
            &doc,
            None,
            &f.to_string(),
            None,
            &V::Null,
            PasteMode::WithInputs
        )
        .is_err()
    );
    verify(&doc)
}

#[test]
fn clipboard_connected_reroutes() -> Result<()> {
    let mut doc = parse(include_str!("../../examples/reroutes.json"))?;
    doc["extra"]["linkExtensions"][1]["label"] = json!("源图");
    for (selected, path) in [
        (vec![], vec![1, 2]),
        (vec![2], vec![1, 4]),
        (vec![1, 2], vec![4, 5]),
    ] {
        let f = selection_with_points(&doc, None, &[4], &selected.iter().copied().collect())?;
        for data in [
            f.to_string(),
            exchange::extract(&exchange::html(&f)?).unwrap(),
        ] {
            let (out, _, skipped) =
                paste_with_catalog(&doc, None, &data, None, &V::Null, PasteMode::WithInputs)?;
            assert_eq!(skipped, 0);
            let r = Routes::read(&out)?;
            assert_eq!(r.paths[1], [1, 2]);
            assert_eq!(r.paths[6], path);
            assert_eq!(r.points.len(), 3 + selected.len());
            if !selected.is_empty() {
                assert_eq!(pair(&r.points.last().unwrap()["pos"]), [568., 97.]);
            }
            assert_eq!(out["extra"]["linkExtensions"][2]["label"], "源图");
            verify(&out)?;
        }
    }
    let mut bad = selection_with_points(&doc, None, &[4], &HashSet::from([2]))?;
    bad["inputReroutes"][0]["parentId"] = json!(2);
    assert!(
        paste_with_catalog(
            &doc,
            None,
            &bad.to_string(),
            None,
            &V::Null,
            PasteMode::WithInputs
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn clipboard_connected_boundary() -> Result<()> {
    let doc = parse(include_str!("../../examples/routed-subgraph.json"))?;
    let f = selection(&doc, Some(0), &[1])?;
    let (out, _, skipped) = paste_with_catalog(
        &doc,
        Some(0),
        &f.to_string(),
        None,
        &V::Null,
        PasteMode::WithInputs,
    )?;
    assert_eq!(skipped, 0);
    let sub = graph(&out, Some(0));
    assert_eq!(list(&sub["links"]).len(), 8);
    assert_eq!(list(&sub["inputs"][1]["linkIds"]).len(), 2);
    verify(&out)
}

/// 仅由 scripts/compat/paste_inputs.py 提供合成片段和隔离目录。
#[test]
fn clipboard_connected_browser() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_LINK_CLIP_DIR") else {
        return Ok(());
    };
    for file in fs::read_dir(dir)? {
        let path = file?.path();
        if path.extension().is_none_or(|ext| ext != "case") {
            continue;
        }
        let case: V = serde_json::from_slice(&fs::read(&path)?)?;
        let doc = &case["before"];
        let ids = list(&case["ids"])
            .iter()
            .map(|id| {
                list(&doc["nodes"])
                    .iter()
                    .position(|n| &n["id"] == id)
                    .context("未找到示例节点")
            })
            .collect::<Result<Vec<_>>>()?;
        let points = serde_json::from_value(case["points"].clone())?;
        let f = selection_with_points(doc, None, &ids, &points)?;
        fs::write(path.with_extension("html"), exchange::html(&f)?)?;
        for (ext, data) in [("rust", &f), ("browser", &case["data"])] {
            let (out, _, skipped) = paste_with_catalog(
                doc,
                None,
                &data.to_string(),
                Some([1040., 460.]),
                &V::Null,
                PasteMode::WithInputs,
            )?;
            assert_eq!(skipped, 0);
            verify(&out)?;
            fs::write(path.with_extension(ext), out.to_string())?;
        }
    }
    Ok(())
}

/// 在每份本地工作流内选输入最多的根节点，核实所有原输入都连接到同一来源。
/// 只在内存中修改副本，日志不含文件名、节点类型或参数值。
#[test]
fn clipboard_connected_local() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let (mut cases, mut edges) = (0, 0);
    for file in fs::read_dir(dir)? {
        let path = file?.path();
        if path
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let doc = load(&path)?;
        let Some((n, _)) = list(&doc["nodes"]).iter().enumerate().max_by_key(|(_, n)| {
            list(&n["inputs"])
                .iter()
                .filter(|p| !p["link"].is_null())
                .count()
        }) else {
            continue;
        };
        let f = selection(&doc, None, &[n])?;
        let expected = list(&f["inputLinks"]);
        if expected.is_empty() {
            continue;
        }
        for data in [
            f.to_string(),
            exchange::extract(&exchange::html(&f)?).context("剪贴板编码错误")?,
        ] {
            let (out, selected, skipped) =
                paste_with_catalog(&doc, None, &data, None, &V::Null, PasteMode::WithInputs)?;
            let (checked, remaining) = repair_outputs(&out)?;
            ensure!(remaining == repair_outputs(&doc)?.1, "索引错误数量改变");
            verify(&checked)?;
            ensure!(selected.len() == 1 && skipped == 0, "上游未完整复制");
            let original = list(&doc["links"]).len();
            let new = &list(&out["links"])[original..];
            ensure!(expected.len() == new.len(), "外部边数量改变");
            for (a, b) in expected.iter().zip(new) {
                let src = list(&out["nodes"])
                    .iter()
                    .find(|n| &n["id"] == slot(b, 1))
                    .context("来源缺失")?;
                ensure!(
                    list(&src["outputs"][port(b, 2)?]["links"]).contains(slot(b, 0)),
                    "上游缺少反向引用"
                );
                ensure!(
                    [1, 2, 4].iter().all(|&k| slot(a, k) == slot(b, k))
                        && slot(b, 3) == &out["nodes"][selected[0]]["id"],
                    "外部边端点变化"
                );
            }
        }
        cases += 1;
        edges += expected.len();
    }
    println!("clipboard_connected files={cases} inputs={edges} formats=2 submitted=0");
    Ok(())
}

/// 纯框粘贴必须与图的端口和定义完全隔离。原图和目标图的计数器可能不同。
#[test]
fn clipboard_group_subgraph_and_malformed_payloads() -> Result<()> {
    let doc = json!({"nodes":[],"state":{"lastGroupId":45},"definitions":{"subgraphs":[
        {"id":"sub","nodes":[],"state":{"lastGroupId":9},"links":[],"extra":{"unknown":true}}
    ]}});
    let groups = json!([{"id":1,"bounding":[1,2,200,150,"extension"]},{"id":2,"bounding":[40,50,70,80],"flags":{"pinned":true}}]);
    let fragment = group_fragment(list(&groups))?;
    let html = exchange::extract(&exchange::html(&fragment)?).unwrap();
    for data in [html, fragment.to_string()] {
        let (mut result, selected, skipped) = paste_with_catalog(
            &doc,
            Some(0),
            &data,
            Some([-2., 10.]),
            &V::Null,
            PasteMode::WithInputs,
        )?;
        assert!(selected.is_empty() && skipped == 0);
        let g = graph_mut(&mut result, Some(0));
        assert_eq!(g["groups"][0]["id"], 46);
        assert_eq!(g["groups"][1]["id"], 47);
        assert_eq!(g["state"]["lastGroupId"], 47);
        assert_eq!(g["groups"][0]["bounding"][4], "extension");
        assert_eq!(pair(&g["groups"][0]["bounding"]), [-2., 10.]);
        assert_eq!(g["groups"][1]["bounding"], groups[1]["bounding"]);
        g.as_object_mut().unwrap().shift_remove("groups");
        g["state"]["lastGroupId"] = json!(9);
        assert_eq!(doc, result);
    }
    for k in [
        "links",
        "inputLinks",
        "reroutes",
        "inputReroutes",
        "subgraphs",
        "floatingLinks",
        "definitions",
        "extra",
        "version",
    ] {
        let mut bad = fragment.clone();
        bad[k] = json!([{}]);
        assert!(
            paste_document(&doc, None, &bad.to_string(), None).is_err(),
            "{k}"
        );
    }
    let mut full = doc.clone();
    full["state"]["lastGroupId"] = json!(u64::MAX - 1);
    assert!(paste_document(&full, None, &fragment.to_string(), None).is_err());
    Ok(())
}

/// 联机对照脚本仅传递合成框的 HTML。空环境仍执行上方常规往返测试。
#[test]
fn clipboard_group_browser() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_GROUP_CASES") else {
        return Ok(());
    };
    let dir = Path::new(&dir);
    let cases: V = serde_json::from_str(&fs::read_to_string(dir.join("browser.json"))?)?;
    ensure!(!list(&cases).is_empty(), "没有浏览器样例");
    let mut output = vec![];
    for case in list(&cases) {
        let payload = exchange::extract(text(&case["html"])).context("缺少原版剪贴板")?;
        let (doc, ids) = paste_document(&blank(), None, &payload, Some([50., 100.]))?;
        ensure!(
            ids.is_empty() && list(&doc["nodes"]).is_empty(),
            "复制了内部节点"
        );
        let html = exchange::html(&group_fragment(list(&case["selected"]))?)?;
        output.push(json!({"html":html,"groups":doc["groups"]}));
    }
    fs::write(dir.join("native.json"), serde_json::to_vec(&output)?)?;
    Ok(())
}
