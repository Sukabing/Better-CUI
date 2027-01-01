//! 目录搜索与默认节点预览的交互回归。

use super::*;
use crate::app::tests::{gesture, tick};
use egui::{Context, Event as Input, Modifiers, pos2};

mod insert_reference;
mod rank_reference;

#[test]
#[ignore = "由 scripts/compat/search_rank_reference.py 提供原版搜索快照"]
fn browser_search_rank() -> Result<()> {
    rank_reference::verify()
}

/// 底层画布同样绘制 images 和 MASK。只匹配弹窗范围内最上层的完整控件文本。
fn control(ctx: &Context, a: &mut App, label: &str) -> Pos2 {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
        ..Default::default()
    };
    let mut frame = ctx.run_ui(raw, |ui| a.ui(ui));
    frame.textures_delta.clear();
    let pos = frame
        .shapes
        .iter()
        .rev()
        .find_map(|shape| {
            if let egui::Shape::Text(t) = &shape.shape
                && t.galley.text() == label
            {
                let at = t.pos + t.galley.size() * 0.5;
                if at.x >= 195. && at.x <= 1246. && shape.clip_rect.contains(at) {
                    return Some(at);
                }
            }
            None
        })
        .unwrap_or_else(|| panic!("未找到弹窗文本 {label}"));
    println!("node_picker click={label} at={pos:?}");
    pos
}

fn setup() -> Result<(Context, App)> {
    let ctx = Context::default();
    let mut a = App::new(parse(crate::SAMPLE)?, None, String::new());
    a.event(&ctx, Event::Catalog(json!({
        "First":{"input":{"required":{"image":["IMAGE"]}},"output":["IMAGE"],"category":"images/tools","search_aliases":["reverse colors"],"python_module":"nodes"},
        "Second":{"input":{"required":{"mask":["MASK"]}},"output":["IMAGE"],"category":"images/from_mask","python_module":"custom_nodes.ComfyUI-Sample@2"},
        "Different":{"input":{"required":{"image":["IMAGE"]}},"output":["MASK"],"category":"images_extra","python_module":"nodes"},
        "Other":{"input":{"required":{"data":["*"]}},"output":["*"],"category":"misc","python_module":"custom_nodes.Extra"}
    })));
    a.open_picker(pos2(400., 240.), None)?;
    for _ in 0..4 {
        tick(&ctx, &mut a, vec![]);
    }
    Ok((ctx, a))
}

fn names(p: &Picker) -> Vec<&str> {
    p.matches
        .iter()
        .map(|i| p.entries.as_ref().unwrap()[*i].class.as_str())
        .collect()
}
#[test]
fn picker_facets_and_refresh() -> Result<()> {
    let (ctx, mut a) = setup()?;
    let p = a.search.as_mut().unwrap();
    p.query = "i:IMAGE o:IMAGE c:images".into();
    p.filter();
    assert_eq!(names(p), ["First"]);
    p.query = "s:sample o:IMAGE".into();
    p.filter();
    assert_eq!(names(p), ["Second"]);
    p.query = "i:IMAGE o:IMAGE".into();
    p.filter();
    assert_eq!(names(p)[0], "First");
    assert!(names(p).contains(&"Other"));
    p.filters.values[0] = "MASK".into();
    p.filters.category = "images".into();
    p.query.clear();
    p.filter();
    assert_eq!(names(p), ["Second"]);
    tick(&ctx, &mut a, vec![]);
    assert!(a.search.as_ref().unwrap().preview.is_some());
    a.event(
        &ctx,
        Event::Catalog(json!({"Different":{"input":{},"output":["MASK"],"category":"other"}})),
    );
    tick(&ctx, &mut a, vec![]);
    let p = a.search.as_mut().unwrap();
    assert!(p.matches.is_empty() && p.preview.is_none());
    p.filters.reset();
    p.filter();
    assert!(names(p).contains(&"Different"));
    assert_eq!(a.doc, a.saved);
    Ok(())
}

#[test]
fn picker_dynamic_types() {
    let info = facets::Info::new(
        &json!({
            "input":{"required":{"x":["COMFY_MATCHTYPE_V3",{"template":{"template_id":"T","allowed_types":"IMAGE,MASK"}}],
                "mode":["COMFY_DYNAMICCOMBO_V3",{"options":[
                    {"inputs":{"optional":{"in":["COMFY_AUTOGROW_V3",{"template":{"input":{"required":{"a":["FLOAT"]}}}}]}}},
                    {"inputs":{"required":{"aux":["COMFY_MATCHTYPE_V3",{"template":{"template_id":"T","allowed_types":"LATENT"}}]}}}
                ]}],
                "choice":[["private.ckpt","name"]]},"hidden":{"xyz":["TEXT"]}},
            "output":["COMFY_MATCHTYPE_V3","IMAGE,STRING"],"output_matchtypes":["T"]
        }),
        "a",
        "node",
    );
    assert_eq!(info.inputs, ["IMAGE", "MASK", "FLOAT", "LATENT", "COMBO"]);
    assert_eq!(info.outputs, ["IMAGE", "MASK", "LATENT", "STRING"]);
}

/// 鼠标选择结果的松开事件不能透传为放置确认，关闭预览也不能影响落点。
#[test]
fn picker_mouse_follow_and_preview() -> Result<()> {
    let (ctx, mut app) = setup()?;
    set_preview(&ctx, false);
    tick(&ctx, &mut app, vec![Input::Text("reverse colors".into())]);
    tick(&ctx, &mut app, vec![]);
    assert!(app.search.as_ref().unwrap().preview.is_none());
    let row = control(&ctx, &mut app, "First");
    gesture(&ctx, &mut app, row, row);
    assert!(app.placing_search() && app.search.is_none());
    let node = &app.g()["nodes"][6];
    let [x, y] = pair(&node["pos"]);
    let initial = pos2(x + pair(&node["size"])[0] * 0.5, y - 10.);
    assert!(initial.distance(app.canvas.world(row)) < 0.01);
    let destination = pos2(650., 384.);
    tick(&ctx, &mut app, vec![Input::PointerMoved(destination)]);
    let node = &app.g()["nodes"][6];
    let [x, y] = pair(&node["pos"]);
    let pointer = pos2(x + pair(&node["size"])[0] * 0.5, y - 10.);
    assert!(pointer.distance(app.canvas.world(destination)) < 0.01);
    let space = |pressed| Input::Key {
        key: Key::Space,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let shifted = destination + vec2(35., 30.);
    tick(
        &ctx,
        &mut app,
        vec![space(true), Input::PointerMoved(shifted)],
    );
    let frozen = pair(&app.g()["nodes"][6]["pos"]);
    assert!(pos2(x, y).distance(frozen.into()) < 0.01);
    let delta = vec2(20., 15.);
    tick(
        &ctx,
        &mut app,
        vec![space(false), Input::PointerMoved(shifted + delta)],
    );
    let expected = pos2(x, y) + delta / app.canvas.zoom;
    assert!(expected.distance(pair(&app.g()["nodes"][6]["pos"]).into()) < 0.01);
    gesture(&ctx, &mut app, shifted + delta, shifted + delta);
    assert!(!app.placing_search());
    let after = app.doc.clone();
    tick(&ctx, &mut app, vec![Input::PointerMoved(pos2(500., 300.))]);
    assert_eq!(app.doc, after);
    assert_eq!(app.undo.len(), 1);
    app.history(false);
    assert_eq!(app.doc, app.saved);
    Ok(())
}

#[test]
fn picker_alias_category_click_and_undo() -> Result<()> {
    let (ctx, mut a) = setup()?;
    let cat = control(&ctx, &mut a, "images");
    gesture(&ctx, &mut a, cat, cat);
    tick(&ctx, &mut a, vec![]);
    assert_eq!(a.search.as_ref().unwrap().filters.category, "images");
    tick(&ctx, &mut a, vec![Input::Text("reverse colors".into())]);
    assert_eq!(names(a.search.as_ref().unwrap()), ["First"]);
    assert_eq!(a.doc, a.saved);
    tick(
        &ctx,
        &mut a,
        vec![Input::Key {
            key: Key::Enter,
            pressed: true,
            physical_key: None,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(a.search.is_none());
    assert_eq!(a.doc["nodes"][6]["type"], "First");
    a.history(false);
    assert_eq!(a.doc, a.saved);
    Ok(())
}

/// 只导出隔离夹具的类名、别名和类型供原版逐项比较，不读取用户工作流的文本。
#[test]
#[ignore = "需本地隔离服务与原版浏览器脚本"]
fn picker_index_reference() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base == "http://127.0.0.1:18189", "仅允许隔离服务");
    let catalog = backend::catalog(&base)?;
    let (_, mut a) = setup()?;
    let p = a.search.as_mut().unwrap();
    let weights = backend::search_weights(&base)?;
    ensure!(weights.contains_key("LoadImage"), "前端频率资源不可用");
    // 此脚本直接对照完整的搜索服务，弹窗前 64 项由 rank_reference 单独验证。
    p.modal = false;
    p.index(&catalog, &weights);
    let mut snapshot = json!({"nodes":{},"queries":{}});
    for e in p.entries.as_ref().unwrap() {
        if !catalog[&e.class].is_object() {
            continue;
        }
        let n = &e.info;
        snapshot["nodes"][&e.class] =
            json!([n.inputs, n.outputs, n.source, e.detail, n.aliases, e.name]);
    }
    for q in [
        "i:IMAGE",
        "o:MASK",
        "i:MODEL o:MODEL",
        "i:LATENT o:IMAGE",
        "i:CLIP o:CONDITIONING",
        "i:STRING",
        "o:AUDIO",
        "i:COMBO",
        "o:VIDEO",
        "reverse colors",
        "txt2img",
    ] {
        p.query = q.into();
        p.filter();
        snapshot["queries"][q] = json!(names(p));
    }
    // 比较原版可见集合和真实排序。计时只含已有索引上的查询，不含服务与绘制开销。
    let mut durations = vec![];
    for q in [
        "image",
        "load",
        "clip",
        "mask",
        "sampler",
        "vae",
        "lora",
        "latent",
        "save",
        "ksamplr",
        "ksamper",
        "samplre",
        "imgeinvert",
        "chekpointloader",
        "reszie",
        "img2img",
        "text encode",
        "image load",
        "load image",
        "ImageScale",
        "upscale",
        "blur",
        "decode",
        "resize",
        "reverse colors",
        "txt2img",
        "controlnet",
        "video",
        "load vae",
        "图像",
        "加载图像",
        "保存图像",
        "采样",
        "反转",
        "图像 缩放",
        "^image",
        "=ksampler",
        "image$",
        "sampler | invert",
        "'scale",
        "i:IMAGE o:IMAGE resze",
        "resze",
        "latnet",
        "invert",
        "ImageInver",
        "model",
        "=KSamplerAdvanced",
        "\"load image\"",
        "^vae",
        "'image !save",
        "^clip !vision",
        "i:IMAGE,MASK",
        "o:*",
        "o:IMAGE ^image",
        "i:MODEL ksamp",
        "image | mask",
        "upscle",
        "vae decode",
        "empty latent",
        "cliptextenode",
        "load chckpoint",
        "vidoe",
        "k采样",
        "遮罩",
        "文本",
        "音频",
        "视频",
        "噪波",
        "图像转换",
        "LoRA加载器",
        "模型",
        "批处理",
        "Lora loader",
        "sample",
        "latent image",
        "text",
        "inpaint",
        "vae enode",
        "sdxl",
        "image scale",
        "save imge",
        "noise",
        "conditioning",
        "flux",
        "batch",
        "unet",
        "control net",
        "sampl",
        "ckpt",
        "load checkpoint",
        "clip text",
        "vae encode",
        "upscale model",
        "add noise",
        "image to mask",
        "KSamplerAdvanced",
        "background",
        "depth",
        "image mask",
        "mask image",
        "K采样器（高级）",
    ] {
        p.query = q.into();
        let start = std::time::Instant::now();
        p.filter();
        durations.push(start.elapsed().as_micros());
        snapshot["search"][q] = json!(names(p));
    }
    durations.sort_unstable();
    println!(
        "picker_search queries={} p50_us={} p95_us={} max_us={}",
        durations.len(),
        durations[durations.len() / 2],
        durations[durations.len() * 95 / 100],
        durations.last().unwrap()
    );
    // 另做不依赖手选词的覆盖检查。每个合格的可见类名删去中间一个字母，
    // 每个中文标题取开头两个字。去重后保留完整列表，由浏览器脚本独立计算参照。
    let mut sweep = std::collections::BTreeSet::new();
    for e in p
        .entries
        .iter()
        .flatten()
        .filter(|e| !e.info.hidden && catalog[&e.class].is_object())
    {
        if (6..=28).contains(&e.class.len()) && e.class.bytes().all(|c| c.is_ascii_alphanumeric()) {
            let mut typo = e.class.clone();
            typo.remove(typo.len() / 2);
            sweep.insert(typo);
        }
        let prefix: String = e.name.chars().take(2).collect();
        if prefix.chars().count() == 2 && prefix.chars().all(|c| ('一'..='鿿').contains(&c)) {
            sweep.insert(prefix);
        }
    }
    for q in sweep {
        p.query = q.clone();
        p.filter();
        snapshot["sweep"][q] = json!(names(p));
    }
    std::fs::write("target/nodebox-native.json", serde_json::to_vec(&snapshot)?)?;
    println!(
        "picker_reference classes={}",
        snapshot["nodes"].as_object().unwrap().len()
    );
    Ok(())
}

/// 在真实弹窗点击筛选菜单。按 Esc 先关菜单，再关搜索，不应在主画布执行命令。
#[test]
fn picker_popup_type_and_cancel() -> Result<()> {
    let (ctx, mut a) = setup()?;
    let click = |a: &mut App, label: &str| {
        let at = control(&ctx, a, label);
        gesture(&ctx, a, at, at);
        for _ in 0..3 {
            tick(&ctx, a, vec![]);
        }
    };
    click(&mut a, "全部输入");
    assert!(egui::Popup::is_any_open(&ctx));
    click(&mut a, "MASK");
    let p = a.search.as_ref().unwrap();
    assert_eq!(p.filters.values[0], "MASK");
    assert_eq!(names(p)[0], "Second");
    click(&mut a, "清除筛选");
    assert!(!a.search.as_ref().unwrap().filters.active());
    click(&mut a, "全部输出");
    let escape = Input::Key {
        key: Key::Escape,
        pressed: true,
        physical_key: None,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    tick(&ctx, &mut a, vec![escape.clone()]);
    tick(&ctx, &mut a, vec![]);
    assert!(a.search.is_some() && !egui::Popup::is_any_open(&ctx));
    tick(&ctx, &mut a, vec![escape]);
    assert!(a.search.is_none());
    assert_eq!(a.doc, a.saved);
    Ok(())
}

/// 逐类构造并栅格化默认预览，检查滚动期间未改图。只在隔离服务上输出示例截图。
#[test]
#[ignore = "需本机的隔离节点目录"]
fn picker_every_preview() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base == "http://127.0.0.1:18189", "仅允许隔离服务");
    let mut a = App::new(parse(crate::SAMPLE)?, None, String::new());
    a.catalog = backend::catalog(&base)?;
    a.open_picker(pos2(0., 0.), None)?;
    // 穷举目录时也包含新建节点面板默认折叠的旧节点与调试节点。
    a.search.as_mut().unwrap().filters.include_hidden = true;
    a.search_weights = backend::search_weights(&base)?;
    let mut cpu = crate::native::Cpu::new();
    cpu.snapshot(&mut a, None)?;
    let count = a.search.as_ref().unwrap().matches.len();
    ensure!(count > 100, "夹具目录不可用");
    for row in 0..count {
        let picker = a.search.as_mut().unwrap();
        picker.row = row;
        picker.keyboard = true;
        picker.scroll = true;
        cpu.snapshot(&mut a, None)?;
        let p = a.search.as_ref().unwrap();
        ensure!(
            p.preview
                .as_ref()
                .is_some_and(|v| v.class == p.entries.as_ref().unwrap()[p.matches[row]].class),
            "预览不同步，行 {row}"
        );
        ensure!(a.doc == a.saved && a.undo.is_empty(), "预览修改了工作流");
    }
    println!("picker_previews classes={count} rendered={count} modified=0 submitted=0");
    // 以原件中的实际类名逐一搜索。缺少后端实现的类型单独计数，不能用同名子串代替。
    if let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") {
        let (mut files, mut nodes, mut found, mut unavailable) = (0, 0, 0, 0);
        let picker = a.search.as_mut().unwrap();
        for item in std::fs::read_dir(dir)? {
            let path = item?.path();
            if !path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let doc = load(&path)?;
            files += 1;
            for graph in std::iter::once(&doc).chain(subgraphs(&doc)) {
                for node in list(&graph["nodes"]) {
                    let class = text(&node["type"]);
                    nodes += 1;
                    if !a.catalog[class].is_object()
                        && class != legacy::CLASS
                        && class != crate::primitive::CLASS
                        && !crate::notes::TYPES.contains(&class)
                    {
                        unavailable += 1;
                        continue;
                    }
                    picker.query = class.to_owned();
                    picker.filter();
                    ensure!(
                        names(picker).first() == Some(&class),
                        "按完整类名未将实际节点排在首位"
                    );
                    found += 1;
                }
            }
        }
        println!(
            "picker_local files={files} nodes={nodes} first={found} outside_catalog={unavailable} submitted=0 written=0"
        );
    }
    let p = a.search.as_mut().unwrap();
    p.filters.include_hidden = false;
    p.filters.index(p.entries.as_deref().unwrap());
    p.filters.category = "image".into();
    p.filters.values[0] = "IMAGE".into();
    p.filters.values[1] = "IMAGE".into();
    p.query = "resize".into();
    p.filter();
    cpu.snapshot(
        &mut a,
        Some(std::path::Path::new("target/nodebox-filtered.png")),
    )?;
    let p = a.search.as_mut().unwrap();
    p.filters.reset();
    p.query = "ksamplr".into();
    p.filter();
    ensure!(
        names(p).first() == Some(&"KSampler"),
        "错拼时未选中 KSampler"
    );
    cpu.snapshot(
        &mut a,
        Some(std::path::Path::new("target/searchqa-typo.png")),
    )?;
    ensure!(
        a.doc == a.saved && !a.search.as_ref().unwrap().matches.is_empty(),
        "预览修改了原图或无候选"
    );
    Ok(())
}

/// 近似命中只影响文字。精确端口、同名类、短词、插件冒号和引用短语仍可区分。
#[test]
fn picker_typo_terms_and_visibility() -> Result<()> {
    let (ctx, mut a) = setup()?;
    let catalog = json!({
        "KSamplerAdvanced":{"category":"test","input":{"required":{"m":["MODEL"]}}},
        "KSampler":{"category":"test","input":{"required":{"m":["MODEL"]}},"search_aliases":["txt2img","sample image"]},
        "KSampleDev":{"category":"test","dev_only":true},
        "Old":{"category":"test","deprecated":true},
        "Layer: Test":{"category":"test","input":{"required":{"x":["IMAGE"]}}},
        "ModelMergeSimple":{"category":"test"},
        "Wrong":{"category":"test","display_name":"KSamp"},
    });
    a.event(&ctx, Event::Catalog(catalog));
    tick(&ctx, &mut a, vec![]);
    let p = a.search.as_mut().unwrap();
    for (q, first) in [
        ("ksamplr", "KSampler"),
        ("i:IMAGE,MODEL ksamplr", "KSampler"),
        ("^ksampler !advanced", "KSampler"),
        ("=txt2img", "KSampler"),
        ("advanced$", "KSamplerAdvanced"),
        ("=missing | =ksampler", "KSampler"),
        ("=\"sample image\"", "KSampler"),
        ("Layer: Test", "Layer: Test"),
        ("模型融合", "ModelMergeSimple"),
    ] {
        p.query = q.into();
        p.filter();
        assert_eq!(names(p).first(), Some(&first), "{q}");
    }
    for q in [
        "i:IMAGE ksamplr",
        "=KSampleDev",
        "=Old",
        "=txt2im",
        "i:MODLE ksamplr",
        "ksx",
        "\"",
    ] {
        p.query = q.into();
        p.filter();
        assert!(names(p).is_empty(), "{q}");
    }
    p.query = "test".into();
    p.filter();
    assert_eq!(names(p), ["Layer: Test"]);
    p.filters.expanded = true;
    p.filter();
    assert!(names(p).contains(&"KSampler"));
    p.query = "=old".into();
    p.filter();
    let at = control(&ctx, &mut a, "显示弃用和开发节点");
    gesture(&ctx, &mut a, at, at);
    tick(&ctx, &mut a, vec![]);
    assert_eq!(names(a.search.as_ref().unwrap()), ["Old"]);
    assert_eq!(a.doc, a.saved);
    Ok(())
}

/// 服务可能晚于搜索框出现。权重变化只影响之后的查询，离线切换使旧回包失效。
#[test]
fn picker_weights_preserve_open_selection() -> Result<()> {
    let (ctx, mut a) = setup()?;
    let before = a.search.as_ref().unwrap().matches.clone();
    let request = a.weight_request;
    a.event(
        &ctx,
        Event::SearchWeights(request, [("Second".into(), 90.5)].into()),
    );
    let p = a.search.as_mut().unwrap();
    assert_eq!(p.matches, before);
    p.filter();
    assert_eq!(names(p)[0], "Second");
    a.use_snapshot(a.catalog.clone())?;
    a.event(
        &ctx,
        Event::SearchWeights(request, [("First".into(), 100.)].into()),
    );
    assert!(a.search_weights.is_empty());
    assert_eq!(
        class_title(
            "KSampler",
            &json!({"python_module":"custom_nodes.mine","display_name":"外部采样"})
        ),
        "外部采样"
    );
    Ok(())
}

/// 用输入事件覆盖 IME 之外的错拼，必须确认屏幕上真实选中的类，且一次撤销即可复原。
#[test]
fn picker_typo_enter_and_undo() -> Result<()> {
    let (ctx, mut a) = setup()?;
    tick(&ctx, &mut a, vec![Input::Text("reverse colrs".into())]);
    assert_eq!(names(a.search.as_ref().unwrap()), ["First"]);
    tick(
        &ctx,
        &mut a,
        vec![Input::Key {
            key: Key::Enter,
            pressed: true,
            physical_key: None,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert_eq!(a.doc["nodes"][6]["type"], "First");
    assert_eq!(a.undo.len(), 1);
    a.history(false);
    assert_eq!(a.doc, a.saved);
    Ok(())
}

/// 从未连接状态打开窗口，覆盖真实后台线程、权重到达、错拼建节点、接线与撤销。
#[test]
#[ignore = "需要本机隔离服务"]
fn picker_async_first_connection() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base == "http://127.0.0.1:18189", "仅允许隔离服务");
    let mut a = App::new(parse(crate::SAMPLE)?, None, base);
    let ctx = Context::default();
    a.open_picker(pos2(410., 200.), Some(LinkStart::Output((Some(0), 0))))?;
    // ui 在每次 tick 内会读尽通道，不能再在测试外层等待同一条 Ready 事件。
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while (a.busy || a.search_weights.is_empty()) && std::time::Instant::now() < deadline {
        tick(&ctx, &mut a, vec![]);
        std::thread::sleep(Duration::from_millis(4));
    }
    tick(&ctx, &mut a, vec![]);
    ensure!(
        !a.busy && !a.search_weights.is_empty(),
        "加载目录和排序表失败"
    );
    tick(&ctx, &mut a, vec![Input::Text("imgeinvert".into())]);
    assert_eq!(
        names(a.search.as_ref().unwrap()).first(),
        Some(&"ImageInvert")
    );
    tick(
        &ctx,
        &mut a,
        vec![Input::Key {
            key: Key::Enter,
            pressed: true,
            physical_key: None,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert_eq!(a.doc["nodes"][6]["type"], "ImageInvert");
    assert_eq!(a.doc["nodes"][6]["inputs"][0]["link"], 6);
    assert_eq!(a.undo.len(), 1);
    save(&a.doc, &PathBuf::from("target/searchqa-typo-forward.json"))?;
    a.history(false);
    assert_eq!(a.doc, a.saved);
    Ok(())
}

/// 反拖普通控件可新建参数，图像端口不得建议通配参数节点。
#[test]
fn primitive_picker_reverse() -> Result<()> {
    let mut a = App::new(parse(crate::SAMPLE)?, None, String::new());
    let original = a.doc.clone();
    a.catalog = json!({});
    for (end, valid) in [((Some(5), 0), false), ((Some(0), 0), true)] {
        a.open_picker(pos2(-50., 30.), Some(LinkStart::Input(end)))?;
        let mut p = a.search.take().unwrap();
        p.index(&a.catalog, &Default::default());
        p.query = "共用参数".into();
        p.filter();
        assert_eq!(names(&p).contains(&crate::primitive::CLASS), valid);
        if valid {
            p.choose(&mut a)?;
            assert_eq!(a.doc["nodes"][6]["widgets_values"], json!([768, "fixed"]));
            verify_links(&a.doc)?;
            a.history(false);
            assert!(a.doc == original);
        }
    }
    Ok(())
}
