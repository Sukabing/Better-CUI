//! 按原版中文弹窗的真实行顺序比较。隔离后端不加载任何私人插件或工作流。
use super::*;

fn picker(image: bool) -> Result<Picker> {
    let graph = parse(crate::SAMPLE)?;
    Ok(Picker {
        modal: true,
        source: if image {
            Some(Source::new(&graph, LinkStart::Output((Some(0), 0)))?)
        } else {
            None
        },
        ..Default::default()
    })
}

#[test]
fn modal_order_and_slots() -> Result<()> {
    let catalog = json!({
        "A":{"input":{"required":{"x":["IMAGE"], "y":["IMAGE"]}}},
        "B":{"input":{"required":{"in":["IMAGE"]}}},
        "C":{"input":{"required":{"any":["*"]}}}
    });
    let weights = [("A".into(), 1.), ("C".into(), 50.), ("B".into(), 10.)].into();
    let mut blank = picker(false)?;
    blank.index(&catalog, &weights);
    assert_eq!(names(&blank), ["A", "C", "B"]);
    let mut image = picker(true)?;
    image.index(&catalog, &weights);
    let ordered = names(&image);
    assert_eq!(&ordered[..3], ["B", "A", "C"]);
    assert_eq!(ordered.iter().filter(|&&s| s == "A").count(), 1);
    image.query = "=A".into();
    image.filter();
    let slots = |p: &Picker| {
        p.matches
            .iter()
            .map(|&i| p.entries.as_ref().unwrap()[i].port.unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(slots(&image), [0]);
    image.filters.expanded = true;
    image.filter();
    assert_eq!(slots(&image), [0, 1]);
    Ok(())
}

#[test]
fn modal_offline_browsing_and_late_weights() -> Result<()> {
    let mut catalog = json!({});
    let mut weights = backend::SearchWeights::new();
    for i in 0..70 {
        let name = format!("TestNode{i:02}");
        catalog[&name] = json!({"input":{},"output":[]});
        weights.insert(name, i as f64 + 1.);
    }
    let mut blank = picker(false)?;
    blank.index(&catalog, &Default::default());
    assert_eq!(names(&blank).last(), Some(&"TestNode69"));
    // 异步收到常用表不应改变眼前的光标，下一次筛选才使用登记顺序。
    blank.weights_arrived(&weights);
    assert_eq!(names(&blank).last(), Some(&"TestNode69"));
    blank.filter();
    let expected: Vec<_> = weights.keys().take(64).map(String::as_str).collect();
    assert_eq!(names(&blank), expected);
    blank.query = "TestNode69".into();
    blank.filter();
    assert_eq!(names(&blank)[0], "TestNode69");
    Ok(())
}

pub(super) fn verify() -> Result<()> {
    let path = std::env::var("BETTER_CUI_SEARCH_RANK")?;
    let mut reference: V = serde_json::from_slice(&std::fs::read(path)?)?;
    let weights: backend::SearchWeights = serde_json::from_value(reference["weights"].take())?;
    let library = blueprints::Library::from_reference(&reference["blueprints"])?;
    let catalog = &reference["catalog"];
    let cases = list(&reference["cases"]);
    ensure!(!cases.is_empty() && !weights.is_empty(), "搜索对照数据为空");
    let mut compared = 0;
    let mut rows = 0;
    let mut errors = 0;
    for mode in ["blank", "image"] {
        let mut p = picker(mode == "image")?;
        p.index_all(catalog, &weights, &library);
        for case in cases.iter().filter(|c| c["mode"] == mode) {
            p.query = text(&case["query"]).into();
            p.filter();
            let raw = list(&case["raw_classes"]);
            // 比较原版可见行的完整顺序，蓝图与普通类共享 64 行上限。
            let expected: Vec<_> = raw.iter().map(text).collect();
            let got = names(&p);
            ensure!(got.len() <= 64, "超出原版搜索上限");
            if got != expected {
                let at = got
                    .iter()
                    .zip(&expected)
                    .take_while(|(x, y)| x == y)
                    .count();
                eprintln!(
                    "{mode} {:?} at={at} rust={:?} browser={:?} lengths={}/{}",
                    p.query,
                    &got[at..(at + 4).min(got.len())],
                    &expected[at..(at + 4).min(expected.len())],
                    got.len(),
                    expected.len()
                );
                errors += 1;
            }
            if let Some(slot) = case["slot"].as_u64() {
                let first = &p.entries.as_ref().unwrap()[p.matches[0]];
                assert_eq!(first.port.unwrap() as u64, slot, "{}", p.query);
            }
            compared += 1;
            rows += expected.len();
        }
    }
    ensure!(
        compared == cases.len() && errors == 0,
        "排序不符 {errors}/{compared}"
    );
    println!("search_rank cases={compared} rows={rows}");
    Ok(())
}
