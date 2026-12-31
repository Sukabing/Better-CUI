//! 不接触用户的模型、正文或输出目录。只有编译进测试程序的两张示例图可以排队。
use super::*;
use crate::impact::*;
const MASK: &str = include_str!("../../examples/impact.json");
const TEXT: &str = include_str!("../../examples/weilin.json");

/// 与原版 JS 记录同一系列连线。压缩后除了标签还要检查图中的目标槽号。
fn changes() -> Result<V> {
    let mut n = prompt::create(SWITCH, &META[SWITCH], [0., 0.]);
    n["id"] = json!(1);
    let mut g = json!({"nodes":[n],"links":[],"version":0.4});
    for id in 2..=4 {
        g["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":id,"type":"SolidMask","outputs":[{"type":"MASK","links":[]}]}));
    }
    fn state(g: &V) -> V {
        let n = &g["nodes"][0];
        let ports: Vec<_> = list(&n["inputs"])
            .iter()
            .map(|p| json!([p["name"], p["type"], p["link"]]))
            .collect();
        json!([ports, n["outputs"][0]["type"], n["widgets_values"][0]])
    }
    let mut result = vec![state(&g)];
    for (i, j) in [0, 3, 4].into_iter().enumerate() {
        let old = g.clone();
        wire(&mut g, (Some(i + 1), 0), (Some(0), j))?;
        crate::autogrow::after_links(&mut g, &old, &V::Null);
        result.push(state(&g));
    }
    let n = &mut g["nodes"][0];
    n["widgets_values"][0] = json!(3);
    n["widgets_values_named"] = json!({"select":3});
    n["inputs"][4]["label"] = json!("last");
    for (id, slot) in [(2, 3), (1, 2)] {
        let old = g.clone();
        disconnect(&mut g, &json!(id));
        crate::autogrow::after_links(&mut g, &old, &V::Null);
        let n = &g["nodes"][0];
        assert_eq!(n["inputs"][slot]["label"], "last");
        assert_eq!(n["widgets_values_named"]["select"], n["widgets_values"][0]);
        assert_eq!(list(&g["links"]).last().unwrap()[4], slot);
        result.push(state(&g));
    }
    Ok(V::Array(result))
}

#[test]
fn impact_ports_and_stored_controls() -> Result<()> {
    let states = changes()?;
    assert_eq!(states[3][0][5][0], "input4");
    assert_eq!(states[4][2], 2);
    assert_eq!(states[5][2], 1);
    let mut g = parse(MASK)?;
    let i = list(&g["nodes"])
        .iter()
        .position(|n| n["type"] == SWITCH)
        .unwrap();
    assert_eq!(hint(&g["nodes"][i]), Some(("分支序号由上游决定", false)));
    let old = g.clone();
    disconnect(&mut g, &json!(3));
    crate::autogrow::after_links(&mut g, &old, &V::Null);
    let n = &g["nodes"][i];
    assert_eq!(n["widgets_values"][0], 2);
    assert_eq!(n["inputs"][0]["link"], 9);
    assert_eq!(n["inputs"][2]["name"], "input1");
    let mut n = parse(TEXT)?["nodes"][0].clone();
    assert!(weilin(&n));
    let layout = crate::multiline::Layout::read(&n, offline(&n).unwrap(), 260.).unwrap();
    assert!(layout.rows[0].height > 66.);
    assert_eq!(layout.rows[2].height, 0.);
    n["widgets_values"][4] = json!("unknown");
    assert!(offline(&n).is_none());
    Ok(())
}

#[test]
#[ignore = "需要隔离的 Impact 与 WeiLin 测试服务"]
fn impact_upstream() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base == "http://127.0.0.1:18189", "仅允许隔离服务");
    let m = backend::catalog(&base)?;
    let mut fresh = json!({});
    for class in META.as_object().unwrap().keys() {
        ensure!(
            m[class]["python_module"] == "custom_nodes.better_impact_fixture",
            "缺少测试插件"
        );
        let n = prompt::create(class, &m[class], [0., 0.]);
        let inputs: Vec<_> = list(&n["inputs"])
            .iter()
            .map(|p| text(&p["name"]))
            .collect();
        let mut names = prompt::names(&n, &m[class]);
        if class == WL {
            names.push(BUTTON.to_owned());
        }
        let widgets: Vec<_> = names
            .iter()
            .zip(list(&n["widgets_values"]))
            .map(|(k, v)| json!([k, v]))
            .collect();
        fresh[class] = json!([inputs, widgets]);
    }
    std::fs::write("target/im-defaults.json", serde_json::to_vec(&fresh)?)?;
    std::fs::write("target/im-ports.json", serde_json::to_vec(&changes()?)?)?;
    if let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") {
        let (mut count, mut named, mut linked) = (0, 0, 0);
        for entry in std::fs::read_dir(dir)? {
            let f = entry?;
            if !f.file_type()?.is_file()
                || !f
                    .path()
                    .extension()
                    .is_some_and(|v| v.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let doc = load(&f.path())?;
            for g in std::iter::once(&doc).chain(subgraphs(&doc)) {
                for n in list(&g["nodes"])
                    .iter()
                    .filter(|n| supported(text(&n["type"])))
                {
                    let class = text(&n["type"]);
                    let keys = prompt::names(n, &m[class]);
                    assert_eq!(
                        keys,
                        prompt::names(n, offline(n).with_context(|| format!("{class} 未知布局"))?)
                    );
                    for (j, k) in keys.iter().enumerate() {
                        if let Some(v) = n["widgets_values_named"].get(k) {
                            assert!(v == &n["widgets_values"][j], "{class} 控件序号 {j} 不符");
                            named += 1;
                        }
                    }
                    // 实例展开后，定义内部的节点 ID 前面还带有父图路径。
                    // 只核对能编译的工作流，缺少其他扩展的文件仍做上面的布局检查。
                    if class == SWITCH
                        && let Ok(api) = prompt::compile(&doc, &m)
                    {
                        // 针对根图以及从根图直接引用的实例。外部未接线的提升控件
                        // 展开后为常量，两路 MASK 则仍然必须引用实际来源。
                        let root = std::ptr::eq(g, &doc);
                        for parent in std::iter::once(&doc).filter(|_| root).chain(
                            list(&doc["nodes"])
                                .iter()
                                .filter(|p| !root && p["type"] == g["id"]),
                        ) {
                            let id = if root {
                                key(&n["id"])
                            } else {
                                format!("{}:{}", key(&parent["id"]), key(&n["id"]))
                            };
                            let Some(entry) = api.get(id) else { continue };
                            assert_eq!(entry["class_type"], SWITCH);
                            for p in list(&n["inputs"]).iter().filter(|p| !p["link"].is_null()) {
                                let edge = list(&g["links"])
                                    .iter()
                                    .find(|e| slot(e, 0) == &p["link"])
                                    .context("缺少开关连线")?;
                                let actual = &entry["inputs"][text(&p["name"])];
                                if !root
                                    && slot(edge, 1) == -10
                                    && let prompt::Boundary::Value(Some(value)) =
                                        prompt::boundary_input(g, parent, port(edge, 2)?)
                                {
                                    assert!(
                                        actual == &extensions::literal(value),
                                        "子图控件值不符"
                                    );
                                } else {
                                    assert!(actual.is_array(), "开关输入缺少来源");
                                }
                                linked += 1;
                            }
                        }
                    }
                    count += 1;
                }
            }
        }
        println!("impact_local nodes={count} named={named} linked={linked} submitted=0");
    }
    for branch in [1, 2] {
        let mut doc = parse(MASK)?;
        let n = doc["nodes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|n| n["id"] == 10)
            .unwrap();
        n["widgets_values"][0] = json!(branch);
        prompt::sync_named(n, &m["PrimitiveInt"]);
        let api = prompt::compile(&doc, &m)?;
        assert_eq!(api["5"]["inputs"]["select"], json!(["10", 0]));
        let mut rgb = Vec::new();
        backend::execute(&base, &doc, &api, |e| {
            if let Event::Output(id, img, _, _) = e
                && id == "6"
            {
                assert_eq!(img.resolution(), [160, 96]);
                rgb.extend(img.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]));
            }
        })?;
        assert_eq!(rgb.len(), 160 * 96 * 3);
        for (i, &p) in rgb.as_chunks::<3>().0.iter().enumerate() {
            let inside = (28..88).contains(&(i % 160)) && (16..58).contains(&(i / 160));
            assert_eq!(
                p,
                if branch == 1 || inside {
                    [255; 3]
                } else {
                    [0; 3]
                },
                "pixel {i}"
            );
        }
        std::fs::write(format!("target/im-{branch}.rgb"), &rgb)?;
        println!("impact branch={branch} pixels=15360 mask=exact");
    }
    let doc = parse(TEXT)?;
    let api = prompt::compile(&doc, &m)?;
    assert_eq!(api["1"]["inputs"].get(BUTTON), Some(&V::Null));
    assert_eq!(api["2"]["inputs"][BUTTON], "");
    let mut result = String::new();
    backend::execute(&base, &doc, &api, |e| {
        if let Event::Text(id, body) = e
            && id == "3"
        {
            result = body;
        }
    })?;
    assert_eq!(result, "morning light, misty forest");
    println!("weilin text=match");
    Ok(())
}
