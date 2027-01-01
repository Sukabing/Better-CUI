//! 原版子图预览按实例路径存取。合成图用于验证浏览器回读和真实点击，
//! 本机文件只在内存中注入颜色帧，不读取或保存用户的图片与提示词。
use super::tests::{gesture, text_control, tick};
use super::*;
use crate::{exposures as ex, subgraph};
use egui::{ColorImage, Context};

fn packed() -> Result<V> {
    let d = parse(include_str!("../../examples/branches.json"))?;
    let (mut doc, indices) = subgraph::pack(&d, None, &[5, 6, 7, 8], &Default::default())?;
    let n = &mut doc["nodes"][indices[0]];
    n["size"] = json!([356, 602]);
    n["pos"] = json!([926, 0]);
    n["title"] = json!("子图 · 双路预览");
    // 示例保留实际接线，移除原来只用来框出两条已收起分支的背景框。
    doc["groups"] = json!([]);
    Ok(doc)
}

#[test]
fn exposed_nested_pack_unpack_and_cycles() -> Result<()> {
    let doc = packed()?;
    let n = &doc["nodes"][5];
    assert!(
        ex::visible_path(&doc, "10:6")
            && !ex::visible_path(&doc, "10:7")
            && !ex::visible_path(&doc, "1:6")
    );
    assert_eq!(ex::paths(n, subgraphs(&doc), "10"), ["10:6", "10:9"]);
    let (mut nested, indices) = subgraph::pack(&doc, Some(0), &[0], &Default::default())?;
    let n = &nested["nodes"][5];
    assert_eq!(ex::paths(n, subgraphs(&nested), "10"), ["10:11:6", "10:9"]);
    let opts = ex::choices(
        &graph(&nested, Some(0))["nodes"][indices[0]],
        subgraphs(&nested),
    );
    // 外层仍在依赖该公开名称。不能先删再把名称意外复用到另一份预览。
    assert!(ex::toggle(&nested, Some(0), indices[0], &opts[0]).is_err());
    let (expanded, unpacked) = subgraph::unpack(&nested, Some(0), &indices, &V::Null)?;
    let new_id = key(&graph(&expanded, Some(0))["nodes"][unpacked[0]]["id"]);
    assert_eq!(
        ex::paths(&expanded["nodes"][5], subgraphs(&expanded), "10"),
        [format!("10:{new_id}"), "10:9".into()]
    );
    let class = nested["nodes"][5]["type"].clone();
    graph_mut(&mut nested, Some(0))["nodes"][indices[0]]["type"] = class;
    assert_eq!(
        ex::paths(&nested["nodes"][5], subgraphs(&nested), "10"),
        ["10:9"]
    );
    Ok(())
}

fn image(c: C) -> ColorImage {
    ColorImage::filled([96, 64], c)
}

#[test]
fn exposed_two_instances_and_batch_click() -> Result<()> {
    let mut doc = packed()?;
    let mut copy = doc["nodes"][5].clone();
    copy["pos"] = json!([1330, 0]);
    for port in copy["inputs"].as_array_mut().unwrap() {
        port["link"] = V::Null
    }
    insert(&mut doc, copy)?;
    let ctx = Context::default();
    let mut app = App::new(doc.clone(), None, String::new());
    app.event(
        &ctx,
        Event::Live("10:6".into(), image(C::RED).into(), false),
    );
    tick(&ctx, &mut app, vec![]);
    app.event(
        &ctx,
        Event::Live("11:9".into(), image(C::BLUE).into(), false),
    );
    app.event(
        &ctx,
        Event::Live("10:9".into(), image(C::GREEN).into(), false),
    );
    app.gallery
        .insert(&ctx, "10:9".into(), image(C::WHITE), None, true);
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![])
    }
    let layout = app.geometry.as_ref().unwrap();
    assert_eq!(layout.exposed[&5], ["10:6", "10:9"]);
    assert_eq!(layout.exposed[&6], ["11:9"]);
    // 第一个实例的第二个来源内的第二张缩略图。不能被相邻实例抢走命中。
    let r = layout.rects[5];
    // 96×64 的原图在下半区能原尺寸上下排两张。点第二张后还应留在画布，
    // 键盘只改变 10:9 的下标，不影响相邻实例。再点单图才交给查看器。
    let point = |y: f32| {
        egui::pos2(r.center().x, r.top() + r.height() * y) * app.canvas.zoom + app.canvas.offset
    };
    let at = point(0.71);
    let center = point(0.79);
    gesture(&ctx, &mut app, at, at);
    assert_eq!(app.gallery.focused("10:9"), Some(1));
    assert!(!app.gallery.opened);
    for (key, i) in [(Key::ArrowRight, 0), (Key::ArrowLeft, 1)] {
        let event = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        tick(&ctx, &mut app, vec![event(true), event(false)]);
        assert_eq!(app.gallery.focused("10:9"), Some(i));
        assert_eq!(app.gallery.focused("11:9"), None);
    }
    gesture(&ctx, &mut app, center, center);
    assert_eq!(app.gallery.test_opened(), Some(("10:9", 1)));
    app.gallery.close();
    assert_eq!(app.gallery.nodes.len(), 3);
    assert_eq!(app.doc, doc);
    app.navigate(Some(0));
    tick(&ctx, &mut app, vec![]);
    assert_eq!(app.canvas.prefix, None);
    Ok(())
}

#[test]
fn exposed_toggle_and_history() -> Result<()> {
    let doc = packed()?;
    let ctx = Context::default();
    let mut app = App::new(doc.clone(), None, String::new());
    app.inspect_node("10")?;
    for _ in 0..4 {
        tick(&ctx, &mut app, vec![])
    }
    let at = text_control(&ctx, &mut app, "#6  ", 1100.);
    gesture(&ctx, &mut app, at, at);
    let paths = |app: &App| ex::paths(&app.doc["nodes"][5], subgraphs(&app.doc), "10");
    assert_eq!(paths(&app), ["10:9"]);
    app.history(false);
    assert_eq!(app.doc, doc);
    app.history(true);
    assert_eq!(paths(&app), ["10:9"]);
    Ok(())
}
#[test]
fn exposed_local_and_live() -> Result<()> {
    if let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") {
        let ctx = Context::default();
        let mut count = [0; 3];
        for p in std::fs::read_dir(dir)? {
            let p = p?.path();
            if p.extension()
                .is_none_or(|s| !s.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            count[0] += 1;
            let doc = load(&p)?;
            let mut app = App::new(doc.clone(), None, String::new());
            for (idx, n) in list(&doc["nodes"]).iter().enumerate() {
                let paths = ex::paths(n, subgraphs(&doc), &key(&n["id"]));
                if paths.is_empty() {
                    continue;
                }
                count[1] += 1;
                for path in &paths {
                    count[2] += 1;
                    app.event(&ctx, Event::Live(path.clone(), image(C::BLUE).into(), true));
                }
                tick(&ctx, &mut app, vec![]);
                if n["flags"]["collapsed"] != true {
                    ensure!(
                        app.geometry.as_ref().unwrap().exposed.get(&idx) == Some(&paths),
                        "未显示子图预览"
                    );
                }
                ensure!(app.doc == doc && doc == load(&p)?, "源文件或内存文档已改变");
            }
        }
        println!(
            "exposed_local files={} instances={} synthetic_frames={} submitted=0",
            count[0], count[1], count[2]
        );
    }
    let doc = packed()?;
    let out = std::env::var_os("BETTER_CUI_EXPOSURE_CASES").map(PathBuf::from);
    if let Some(dir) = &out {
        save(&doc, &dir.join("exposed.json"))?;
        let (nested, _) = subgraph::pack(&doc, Some(0), &[0], &Default::default())?;
        save(&nested, &dir.join("nested.json"))?;
    }
    let Ok(base) = std::env::var("BETTER_CUI_TEST_SERVER") else {
        return Ok(());
    };
    if base != "http://127.0.0.1:18189" {
        return Ok(());
    }
    let mut cpu = crate::native::Cpu::new();
    let mut app = App::new(doc.clone(), None, base.clone());
    let catalog = backend::catalog(&base)?;
    let api = prompt::compile(&doc, &catalog)?;
    app.event(&cpu.ctx, Event::Catalog(catalog));
    let done = backend::execute(&base, &doc, &api, |e| app.event(&cpu.ctx, e))?;
    app.event(&cpu.ctx, done);
    app.canvas.selected.push(5);
    app.inspector = true;
    let file = out.map(|p| p.join("exposed.png"));
    cpu.snapshot(&mut app, file.as_deref())?;
    ensure!(
        app.geometry.as_ref().unwrap().exposed[&5] == ["10:6", "10:9"],
        "预览路径错误"
    );
    let a = &app.gallery.nodes["10:6"][0];
    let b = &app.gallery.nodes["10:9"][0];
    assert_ne!(a.thumb.id(), b.thumb.id());
    assert_eq!(a.thumb.resolution(), [768, 512]);
    assert_eq!(b.thumb.resolution(), [768, 512]);
    assert_eq!(app.doc, doc);
    println!(
        "exposed_cpu outputs=10:6,10:9 size=768x512 textures={} document=unchanged",
        app.gallery.nodes.len()
    );
    Ok(())
}

/// 原版 1.58.5 对采样器二次打包后保留了外层 #3，内层公开列表为空。
/// 环境变量仅用于隔离服务里刚生成的原版图，默认用内置图离线复现。
#[test]
fn progress_repair_bridge() -> Result<()> {
    let dir = std::env::var_os("BETTER_CUI_REPAIR_CASES").map(PathBuf::from);
    let doc = if let Some(folder) = &dir {
        load(&folder.join("native.json"))?
    } else {
        let fixture = parse(include_str!("../../scripts/compat/checkpoint.json"))?;
        let mut doc = crate::probe::inference::pack_sample(&fixture, true)?;
        let host = doc["nodes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|n| n["id"] == 11)
            .unwrap();
        host["properties"]["previewExposures"][0]["sourceNodeId"] = json!("3");
        host["properties"]["previewExposures"][0]["custom"] = json!("保留");
        let inner = graph_mut(&mut doc, Some(0))["nodes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|n| n["id"] == 12)
            .unwrap();
        inner["properties"]["previewExposures"] = json!([]);
        doc
    };
    let idx = list(&doc["nodes"])
        .iter()
        .position(|n| n["id"] == 11)
        .unwrap();
    let host = &doc["nodes"][idx];
    assert_eq!(ex::paths(host, subgraphs(&doc), "11"), ["11:5"]);
    let plans = ex::repairs(host, subgraphs(&doc));
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].path, "12:3");
    let mut app = App::new(doc.clone(), None, String::new());
    app.canvas.selected.push(idx);
    app.inspector = true;
    let ctx = Context::default();
    tick(&ctx, &mut app, vec![]);
    let pos = text_control(&ctx, &mut app, "修复嵌套预览 #12:3", 0.);
    assert_eq!(app.doc, doc);
    gesture(&ctx, &mut app, pos, pos);
    let fixed = &app.doc["nodes"][idx];
    assert_eq!(
        ex::paths(fixed, subgraphs(&app.doc), "11"),
        ["11:12:3", "11:5"]
    );
    assert_eq!(
        fixed["properties"]["previewExposures"][0]["custom"],
        host["properties"]["previewExposures"][0]["custom"]
    );
    assert!(ex::repair(&app.doc, None, idx, &plans[0]).is_err());
    if let Some(folder) = &dir {
        save(&app.doc, &folder.join("fixed.json"))?;
    }
    app.history(false);
    assert_eq!(app.doc, doc);
    // 另一份共享定义实例含有同号叶子时，不能擅自替用户挑选其中一份。
    let parent = subgraphs(&app.doc)
        .iter()
        .position(|g| g["id"] == host["type"])
        .unwrap();
    let nodes = graph_mut(&mut app.doc, Some(parent))["nodes"]
        .as_array_mut()
        .unwrap();
    let mut other = nodes.iter().find(|n| n["id"] == 12).unwrap().clone();
    other["id"] = json!(120);
    nodes.push(other);
    assert!(ex::repairs(host, subgraphs(&app.doc)).is_empty());
    assert!(ex::repair(&app.doc, None, idx, &plans[0]).is_err());
    Ok(())
}
