//! 用真实鼠标和文本事件走完“选图 → 保存 → 重开 → 执行 → 撤销”。
//! 服务地址、图和查询均固定，防止在用户图库里进行任何测试请求。
use super::tests::{gesture, text_control, tick};
use super::*;
use egui::Context;
#[path = "board_branch_tests.rs"]
mod branches;

const BASE: &str = "http://127.0.0.1:18189";

fn click(ctx: &Context, a: &mut App, label: &str, x: f32) {
    for _ in 0..4 {
        tick(ctx, a, vec![]);
    }
    let at = text_control(ctx, a, label, x);
    gesture(ctx, a, at, at);
}
fn setup() -> Result<(Context, App)> {
    let ctx = Context::default();
    let mut app = App::new(
        parse(include_str!("../../examples/board.json"))?,
        None,
        BASE.into(),
    );
    app.inspect_node("1")?;
    Ok((ctx, app))
}
#[test]
fn gallery_cancel_and_stale_target() -> Result<()> {
    let (ctx, mut a) = setup()?;
    let d = a.doc.clone();
    click(&ctx, &mut a, "打开图库选图", 1100.);
    assert!(a.board_dialog.is_some());
    click(&ctx, &mut a, "取消", 240.);
    assert!(a.board_dialog.is_none());
    assert!(a.undo.is_empty());
    assert_eq!(d, a.doc);
    a.open_board(0, 0);
    a.doc["nodes"][0]["id"] = json!(199);
    tick(&ctx, &mut a, vec![]);
    assert!(a.board_dialog.is_none());
    assert!(a.undo.is_empty());
    Ok(())
}

#[test]
fn gallery_search_clicks_and_execution() -> Result<()> {
    if std::env::var("BETTER_CUI_TEST_SERVER").as_deref() != Ok(BASE) {
        return Ok(());
    }
    let (ctx, mut a) = setup()?;
    let cat = backend::catalog(BASE)?;
    ensure!(
        cat[crate::board::CLASS]["python_module"] == "custom_nodes.better_board_fixture",
        "测试服务不匹配"
    );
    a.event(&ctx, Event::Catalog(cat));
    let old = a.doc.clone();
    click(&ctx, &mut a, "打开图库选图", 1100.);
    click(&ctx, &mut a, "输入标签…", 280.);
    tick(
        &ctx,
        &mut a,
        vec![egui::Event::Text(r"blue sky, tree \(leaf\)".into())],
    );
    click(&ctx, &mut a, "搜索图片", 240.);
    let ready = |a: &mut App| -> Result<()> {
        let start = std::time::Instant::now();
        while !a
            .board_dialog
            .as_ref()
            .context("选图器已关闭")?
            .picker
            .ready()
        {
            ensure!(start.elapsed().as_secs() < 6, "等待两张图库缩略图超时");
            std::thread::sleep(Duration::from_millis(10));
            tick(&ctx, a, vec![]);
        }
        Ok(())
    };
    ready(&mut a)?;
    click(&ctx, &mut a, "多选", 250.);
    click(&ctx, &mut a, "#102", 250.);
    click(&ctx, &mut a, "#101", 250.);
    assert_eq!(old, a.doc);
    click(&ctx, &mut a, "下一页", 250.);
    click(&ctx, &mut a, "上一页", 250.);
    ready(&mut a)?;
    click(&ctx, &mut a, "替换原列表", 250.);
    assert_eq!(a.undo.len(), 1);
    let reopened = parse(&a.doc.to_string())?;
    let api = prompt::compile(&reopened, &a.catalog)?;
    let entries: V = serde_json::from_str(text(&api["1"]["inputs"]["selection_data"]))?;
    let pair = &entries["selections"];
    assert_eq!(pair[0]["post_id"], "101");
    assert_eq!(pair[1]["post_id"], "102");
    assert_eq!(pair[0]["prompt"], "test series, blue sky");
    assert_eq!(pair[1]["prompt"], r"test series, tree \(leaf\)");
    if let Some(dir) = std::env::var_os("BETTER_CUI_BOARD_CASES") {
        save(&reopened, &PathBuf::from(dir).join("board-search.json"))?;
    }
    let mut frames = vec![];
    let mut prompt_lines = String::new();
    backend::execute(BASE, &reopened, &api, |msg| match msg {
        Event::Output(id, img, _, _) if id == "2" => {
            frames.push((img.resolution(), img.pixels()[0]))
        }
        Event::Text(id, lines) if id == "3" => prompt_lines = lines,
        _ => {}
    })?;
    assert_eq!(
        frames,
        [
            ([64, 48], C::from_rgb(80, 141, 204)),
            ([64, 48], C::from_rgb(75, 150, 100))
        ]
    );
    assert_eq!(
        prompt_lines,
        "test series, blue sky\ntest series, tree \\(leaf\\)"
    );
    a.history(false);
    assert_eq!(a.doc, old);
    println!("gallery_search clicked=102,101 ordered=101,102 images=2 prompts=match undo=match");
    Ok(())
}

#[test]
fn gallery_fixture_append_without_duplicates() -> Result<()> {
    if std::env::var("BETTER_CUI_TEST_SERVER").as_deref() != Ok(BASE) {
        return Ok(());
    }
    let ctx = Context::default();
    let mut a = App::board_sample(&ctx, false, None)?;
    click(&ctx, &mut a, "追加到列表", 230.);
    let first = a.doc.clone();
    let v: V = serde_json::from_str(text(&first["nodes"][0]["widgets_values"][0]))?;
    assert_eq!(list(&v["selections"]).len(), 3);
    assert_eq!(v["selections"][2]["post_id"], "101");
    a.open_board(0, 0);
    a.board_dialog.as_mut().unwrap().picker.fixture(&ctx)?;
    click(&ctx, &mut a, "追加到列表", 230.);
    assert_eq!(a.doc, first);
    assert_eq!(a.undo.len(), 1);
    Ok(())
}

use crate::board::{CLASS, conversion};

/// 在离线测试中只构造必要的目录项，禁止隐式查询图库。
fn random_case(saved: bool) -> Result<(Context, App)> {
    let (ctx, mut a) = setup()?;
    let n = &mut a.doc["nodes"][0];
    let raw = n["widgets_values"][0].clone();
    conversion::sample(n);
    n["size"][1] = json!(1100000);
    if saved {
        n["widgets_values"][4] = raw.clone();
        n["widgets_values_named"]["selection_data"] = raw;
    }
    a.catalog = json!({(CLASS):{
        "input":{"required":{},"hidden":{"selection_data":["STRING"]},"optional":{
            "bypass_image":["IMAGE",{"forceInput":true}],"bypass_prompts":["STRING",{"forceInput":true}]
        }},
        "output":["IMAGE","STRING"],"output_name":["images","prompts"],
        "output_is_list":[true,true],"output_node":true
    }});
    Ok((ctx, a))
}

#[test]
fn boardfix_saved_and_undo() -> Result<()> {
    let (ctx, mut a) = random_case(true)?;
    let old = a.doc.clone();
    click(&ctx, &mut a, "选图并转为固定版", 1100.);
    assert!(a.board_dialog.is_some());
    click(&ctx, &mut a, "取消", 230.);
    assert!(old == a.doc && a.undo.is_empty());
    click(&ctx, &mut a, "选图并转为固定版", 1100.);
    click(&ctx, &mut a, "用原列表转为固定版", 230.);
    let n = &a.doc["nodes"][0];
    let orig = &old["nodes"][0];
    assert_eq!(n["size"][1], 938);
    assert_eq!(
        n["widgets_values"],
        json!([orig["widgets_values"][4], orig["widgets_values"][5], ""])
    );
    assert_eq!(n["widgets_values_named"].as_object().unwrap().len(), 3);
    assert_eq!(
        n["widgets_values_named"]["selection_data"],
        n["widgets_values"][0]
    );
    assert_eq!(n["inputs"], json!(&list(&orig["inputs"])[..2]));
    assert_eq!(n["outputs"], orig["outputs"]);
    verify_links(&a.doc)?;
    let fixed = a.doc.clone();
    assert_eq!(a.undo.len(), 1);
    a.history(false);
    assert_eq!(a.doc, old);
    a.history(true);
    assert_eq!(a.doc, fixed);
    Ok(())
}

#[test]
fn boardfix_reject_unsafe() -> Result<()> {
    let (ctx, mut a) = random_case(true)?;
    let old = a.doc.clone();
    let m = &a.catalog[CLASS];
    for value in ["{}", r#"{"selections":[{"prompt":"  "}]}"#, "null"] {
        assert!(conversion::fixed(&old, 0, m, &json!(value)).is_err());
    }
    for i in 0..7 {
        let mut d = old.clone();
        let n = &mut d["nodes"][0];
        match i {
            0 => n["inputs"][4]["link"] = json!(7),
            1 => n["inputs"][3]["name"] = json!("other"),
            2 => n["widgets_values_named"]["seed"] = json!(43),
            3 => n["widgets_values_named"]["extra"] = json!(42),
            4 => n["outputs"][0]["type"] = json!("AUDIO"),
            5 => n["properties"]["ue_properties"]["widget_ue_connectable"] = json!({"seed":true}),
            _ => d["links"]
                .as_array_mut()
                .unwrap()
                .push(json!([3, 5, 0, 1, 2, "BOOLEAN"])),
        }
        assert!(conversion::plan(&d, 0, m).is_err(), "case {i}");
    }
    a.open_board_conversion(0)?;
    a.catalog[CLASS]["input"]["required"]["random_mode"] = json!(["BOOLEAN"]);
    click(&ctx, &mut a, "用原列表转为固定版", 230.);
    assert!(a.doc == old && a.undo.is_empty() && a.board_dialog.is_none());
    assert!(a.open_board_conversion(0).is_err());
    Ok(())
}

#[test]
fn boardfix_gallery_execution() -> Result<()> {
    if std::env::var("BETTER_CUI_TEST_SERVER").as_deref() != Ok(BASE) {
        return Ok(());
    }
    let (ctx, mut a) = random_case(false)?;
    let cat = backend::catalog(BASE)?;
    ensure!(
        cat[CLASS]["python_module"] == "custom_nodes.better_board_fixture",
        "需要隔离图库"
    );
    a.event(&ctx, Event::Catalog(cat));
    let old = a.doc.clone();
    assert!(prompt::compile(&a.doc, &a.catalog).is_err());
    click(&ctx, &mut a, "选图并转为固定版", 1100.);
    click(&ctx, &mut a, "确认转为固定版", 230.);
    assert!(a.board_dialog.is_some() && a.undo.is_empty());
    a.board_dialog.as_mut().unwrap().picker.fixture(&ctx)?;
    assert_eq!(a.doc, old);
    click(&ctx, &mut a, "确认转为固定版", 230.);
    verify_links(&a.doc)?;
    let reopened = parse(&a.doc.to_string())?;
    let api = prompt::compile(&reopened, &a.catalog)?;
    let inputs = &api["1"]["inputs"];
    assert_eq!(inputs["filter_data"], old["nodes"][0]["widgets_values"][5]);
    assert!(inputs.get("seed").is_none() && inputs.get("random_mode").is_none());
    if let Some(dir) = std::env::var_os("BETTER_CUI_BOARD_CASES") {
        save(&reopened, &PathBuf::from(dir).join("converted.json"))?;
    }
    let mut frames = vec![];
    let mut lines = String::new();
    backend::execute(BASE, &reopened, &api, |msg| match msg {
        Event::Output(id, img, _, _) if id == "2" => {
            frames.push((img.resolution(), img.pixels()[0]))
        }
        Event::Text(id, s) if id == "3" => lines = s,
        _ => {}
    })?;
    assert_eq!(frames, [([64, 48], C::from_rgb(80, 141, 204))]);
    assert_eq!(lines, "test series, blue sky");
    a.history(false);
    assert_eq!(a.doc, old);
    println!("boardfix_execution explicit=1 reopened=match image=64x48 prompt=match undo=match");
    Ok(())
}

/// 真实文件仅做本地编译，选图使用无地址的合成文字。禁止提交、保存或打印文件内容。
#[test]
fn boardfix_local_compile() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    if std::env::var("BETTER_CUI_TEST_SERVER").as_deref() != Ok(BASE) {
        return Ok(());
    }
    let cat = backend::catalog(BASE)?;
    let mut cases = 0;
    let mut compiled = 0;
    let mut drawn = 0;
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if !path
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let old = load(&path)?;
        for (idx, n) in list(&old["nodes"]).iter().enumerate() {
            if !crate::board::mismatch(n, &cat[CLASS]) {
                continue;
            }
            cases += 1;
            crate::board::picker::Picker::new(BASE, conversion::SELECTION, n).verify_saved(n)?;
            let mut d = old.clone();
            let raw = json!(r#"{"selections":[{"prompt":"fixture"}]}"#);
            d["nodes"][idx] = conversion::fixed(&old, idx, &cat[CLASS], &raw)?;
            verify_links(&d)?;
            compiled += usize::from(prompt::compile(&d, &cat).is_ok());
            assert!(d["links"] == old["links"] && load(&path)? == old);
            // 在另一份内存副本上保留随机参数。合成候选只有文字，不能把原工作流
            // 的搜索内容、媒体或其他节点传给测试服务。
            let mut sample = old.clone();
            let mut candidate = crate::board::draw::toggle(&sample, idx, &cat[CLASS])?;
            let count = candidate["widgets_values"][1].as_u64().unwrap_or(0);
            if !(1..=128).contains(&count) {
                continue;
            }
            let entries = (0..count + 2)
                .map(|i| json!({"prompt":format!("test-{i}")}))
                .collect::<Vec<_>>();
            candidate["widgets_values"][4] = json!(json!({"selections":entries}).to_string());
            prompt::sync_named(&mut candidate, &cat[CLASS]);
            // 以真实工作流进入临时抽取入口，不联网。仅将上方合成文字
            // 注入本次排队快照，不把本机文档或它的查询发送给任何服务。
            let mut original = App::new(old.clone(), None, BASE.into());
            original.catalog = cat.clone();
            ensure!(
                original.offer_board_run(false, &[])?
                    && original
                        .board_dialog
                        .as_ref()
                        .is_some_and(|d| !d.picker.hint_state().4),
                "未提供本地抽取或提前搜索"
            );
            let page =
                crate::board::draw::Page::capture(idx, &candidate, &old["links"], &cat[CLASS])?;
            page.apply(&mut sample);
            ensure!(
                original.doc == old
                    && original.serial == 0
                    && original.undo.is_empty()
                    && sample["nodes"][idx] == candidate,
                "临时图库快照不一致"
            );
            verify_links(&sample)?;
            let compiled = prompt::compile(&sample, &cat)?;
            let inputs = &compiled[key(&n["id"])]["inputs"];
            let selected: V = serde_json::from_str(text(&inputs["selection_data"]))?;
            ensure!(
                list(&selected["selections"]).len() == count as usize
                    && inputs.get("random_mode").is_none(),
                "图库抽取数量异常"
            );
            ensure!(
                sample["links"] == old["links"]
                    && sample["nodes"][idx]["inputs"] == n["inputs"]
                    && sample["nodes"][idx]["widgets_values"][2] == n["widgets_values"][2]
                    && load(&path)? == old,
                "本地对照图发生变化"
            );
            drawn += 1;
        }
    }
    println!(
        "boardfix_local eligible={cases} query_roundtrip={cases} compiled={compiled} list_draw_compiled={drawn} temporary={drawn} submitted=0 files_written=0"
    );
    Ok(())
}

/// 实际控件输入覆盖两种槽位布局。保存筛选不应改动选图数据、随机种子或接线。
#[test]
fn gallery_filter_save_reopen_and_convert() -> Result<()> {
    let (ctx, mut a) = random_case(true)?;
    let n = &mut a.doc["nodes"][0];
    let raw = json!(r#"{"startTime":null, "startPage":null,"endTime":null,"extra":[1,2]}"#);
    n["widgets_values"][5] = raw.clone();
    n["widgets_values_named"]["filter_data"] = raw;
    let old = a.doc.clone();
    a.open_board_conversion(0)?;
    click(&ctx, &mut a, "起始页", 240.);
    click(&ctx, &mut a, "页码", 240.);
    tick(&ctx, &mut a, vec![egui::Event::Text("23".into())]);
    click(&ctx, &mut a, "仅保存筛选", 240.);
    assert!(
        a.board_dialog.is_none() && a.undo.len() == 1,
        "{}",
        a.status
    );
    let n = &a.doc["nodes"][0];
    let parsed: V = serde_json::from_str(text(&n["widgets_values"][5]))?;
    assert_eq!(parsed["startPage"], 23);
    assert_eq!(parsed["extra"], json!([1, 2]));
    assert_eq!(
        n["widgets_values"][5],
        n["widgets_values_named"]["filter_data"]
    );
    assert_eq!(n["widgets_values"][2], old["nodes"][0]["widgets_values"][2]);
    assert_eq!(n["widgets_values"][4], old["nodes"][0]["widgets_values"][4]);
    let edited = a.doc.clone();
    a.open_board_conversion(0)?;
    click(&ctx, &mut a, "时间范围", 240.);
    click(&ctx, &mut a, "开始时间", 240.);
    tick(
        &ctx,
        &mut a,
        vec![egui::Event::Text("2024-03-01 00:30".into())],
    );
    click(&ctx, &mut a, "用原列表转为固定版", 240.);
    let n = &a.doc["nodes"][0];
    assert_eq!(
        n["widgets_values"][1],
        n["widgets_values_named"]["filter_data"]
    );
    let parsed: V = serde_json::from_str(text(&n["widgets_values"][1]))?;
    assert_eq!(parsed["startTime"], "2024-03-01T00:30");
    assert!(parsed["startPage"].is_null());
    assert_eq!(parsed["extra"], json!([1, 2]));
    assert_eq!(a.undo.len(), 2);
    a.open_board(0, 0);
    click(&ctx, &mut a, "不限", 240.);
    click(&ctx, &mut a, "取消", 240.);
    assert_eq!(a.undo.len(), 2);
    a.history(false);
    assert_eq!(a.doc, edited);
    a.history(false);
    assert_eq!(a.doc, old);
    println!("gallery_filter save=23 converted=dates extension=kept undo=match");
    Ok(())
}

#[test]
fn gallery_filter_invalid_input_preserves_draft() -> Result<()> {
    let (ctx, mut a) = setup()?;
    let old = a.doc.clone();
    a.open_board(0, 0);
    click(&ctx, &mut a, "起始页", 240.);
    click(&ctx, &mut a, "页码", 240.);
    tick(&ctx, &mut a, vec![egui::Event::Text("0".into())]);
    click(&ctx, &mut a, "仅保存筛选", 240.);
    assert!(a.board_dialog.is_some() && a.undo.is_empty() && a.doc == old);
    click(&ctx, &mut a, "取消", 240.);
    assert!(a.board_dialog.is_none() && a.doc == old);
    Ok(())
}

/// 复现旧图库写入的两个损坏副本。修复由用户选定，不根据选图内容推断。
#[test]
fn boardfix_overwritten_random_flag() -> Result<()> {
    for (button, mode) in [("设为随机模式", true), ("设为固定模式", false)] {
        let (ctx, mut a) = random_case(true)?;
        // 样例有两个下游预览节点，完整编译时也需要它们的声明。
        a.catalog["PreviewImage"] =
            json!({"output_node":true,"input":{"required":{"images":["IMAGE"]}}});
        a.catalog["PreviewAny"] = json!({"output_node":true,"input":{"required":{"source":["*"]}}});
        let node = &mut a.doc["nodes"][0];
        let raw = json!(r#"{"selections":[],"nodeId":"1","_queue_id":"example"}"#);
        node["widgets_values"][0] = raw.clone();
        node["widgets_values_named"]["random_mode"] = raw;
        ensure!(crate::board::invalid_mode(node), "样例结构异常");
        let original = a.doc.clone();
        ensure!(
            prompt::compile(&a.doc, &a.catalog)
                .unwrap_err()
                .to_string()
                .contains(crate::board::INVALID_MODE),
            "未拦截损坏的开关"
        );
        let mut expected = original.clone();
        expected["nodes"][0]["widgets_values"][0] = json!(mode);
        expected["nodes"][0]["widgets_values_named"]["random_mode"] = json!(mode);
        click(&ctx, &mut a, button, 1100.);
        assert_eq!(a.doc, expected);
        assert_eq!(a.undo.len(), 1);
        let compiled = prompt::compile(&a.doc, &a.catalog);
        if mode {
            assert!(
                compiled
                    .unwrap_err()
                    .to_string()
                    .contains(crate::board::MISMATCH)
            );
        } else {
            assert_eq!(
                compiled?["1"]["inputs"]["selection_data"],
                expected["nodes"][0]["widgets_values"][4]
            );
        }
        a.history(false);
        assert_eq!(a.doc, original);
        assert!(a.board_dialog.is_none() && a.serial == 0);
    }
    Ok(())
}

/// 只借用固定版声明。动态种子由客户端处理，执行图不得夹带扩展版的输入。
#[test]
fn board_draw_toggle_undo_and_guards() -> Result<()> {
    let (ctx, mut a) = random_case(true)?;
    let old = a.doc.clone();
    click(&ctx, &mut a, "启用列表抽取", 1100.);
    let n = &a.doc["nodes"][0];
    assert!(crate::board::draw::requested(n), "{}", a.status);
    assert_eq!(n["inputs"], old["nodes"][0]["inputs"]);
    assert_eq!(n["widgets_values"], old["nodes"][0]["widgets_values"]);
    assert_eq!(n["size"], old["nodes"][0]["size"]);
    let marked = a.doc.clone();
    let cat = &a.catalog[CLASS];
    let mut input = json!({"random_mode":true,"random_count":2,"seed":42,"selection_data":n["widgets_values"][4],"bypass_prompts":["98",0]});
    crate::board::adapt(n, cat, &mut input, &marked["links"], true)?;
    assert_eq!(input["bypass_prompts"], json!(["98", 0]));
    assert!(input.get("seed").is_none() && input.get("random_mode").is_none());
    assert_eq!(
        crate::compat::Report::scan(&marked, &a.catalog).incompatible,
        0
    );
    let check = |n: &V| crate::board::draw::resolve(n, &marked["links"], cat, true);
    let (_, order) = check(n)?;
    assert_eq!(order, [1, 0]);
    assert!(crate::board::draw::resolve(n, &marked["links"], cat, false).is_err());
    let mut switched = cat.clone();
    switched["input"]["required"]["random_mode"] = json!(["BOOLEAN", {}]);
    assert!(crate::board::draw::resolve(n, &marked["links"], &switched, true).is_err());
    assert!(crate::board::draw::resolve(n, &json!([[9, 87, 0, 1, 4, "INT"]]), cat, true).is_err());
    for (field, v) in [
        (1, json!(0)),
        (1, json!(3)),
        (3, json!("?")),
        (4, json!("{}")),
        (4, json!("{")),
        (4, json!(r#"{"selections":[{},{}]}"#)),
    ] {
        let mut bad = n.clone();
        bad["widgets_values"][field] = v;
        prompt::sync_named(&mut bad, cat);
        assert!(check(&bad).is_err());
    }
    let mut bad = n.clone();
    bad["inputs"][4]["link"] = json!(90);
    assert!(check(&bad).is_err());
    bad = n.clone();
    bad["widgets_values_named"]["seed"] = json!(43);
    assert!(check(&bad).is_err());
    bad = n.clone();
    bad["properties"]["better_cui_gallery_draw"] = json!("future");
    assert!(check(&bad).is_err());
    click(&ctx, &mut a, "关闭列表抽取", 1100.);
    assert_eq!(a.doc, old);
    a.history(false);
    assert_eq!(a.doc, marked);
    a.history(false);
    assert_eq!(a.doc, old);
    assert_eq!(a.serial, 0);
    Ok(())
}

/// 三个带端口的输入行必须保持先后次序。模式行只作说明，误点不能关掉随机开关。
#[test]
fn board_draw_socket_rows() -> Result<()> {
    let ctx = Context::default();
    let doc = parse(include_str!("../../examples/board-draw.json"))?;
    let mut a = App::new(doc.clone(), None, String::new());
    for _ in 0..4 {
        tick(&ctx, &mut a, vec![]);
    }
    let mode = text_control(&ctx, &mut a, "列表抽取", 0.);
    let count = text_control(&ctx, &mut a, "random_count", 0.);
    let seed = text_control(&ctx, &mut a, "seed", 0.);
    assert!(mode.y < count.y && count.y < seed.y);
    assert!(((seed.y - count.y) - (count.y - mode.y)).abs() < 2.);
    gesture(&ctx, &mut a, mode, mode);
    tick(&ctx, &mut a, vec![]);
    assert!(a.doc == doc && a.widget.is_none() && a.undo.is_empty());
    Ok(())
}

/// 从空列表开始实际点击候选、追加并重开。只使用隔离服务的合成缩略图。
#[test]
fn board_draw_picker() -> Result<()> {
    if std::env::var("BETTER_CUI_TEST_SERVER").as_deref() != Ok(BASE) {
        return Ok(());
    }
    let (ctx, mut a) = random_case(false)?;
    let cat = backend::catalog(BASE)?;
    ensure!(
        cat[CLASS]["python_module"] == "custom_nodes.better_board_fixture",
        "需要隔离图库"
    );
    a.event(&ctx, Event::Catalog(cat));
    a.doc["nodes"][0]["widgets_values"][1] = json!(1);
    prompt::sync_named(&mut a.doc["nodes"][0], &a.catalog[CLASS]);
    click(&ctx, &mut a, "启用列表抽取", 1100.);
    let old = a.doc.clone();
    assert!(prompt::compile(&old, &a.catalog).is_err());
    click(&ctx, &mut a, "编辑抽取候选", 1100.);
    a.board_dialog
        .as_mut()
        .context("候选编辑器未打开")?
        .picker
        .fixture(&ctx)?;
    click(&ctx, &mut a, "追加到列表", 230.);
    assert!(a.board_dialog.is_none() && a.doc != old, "{}", a.status);
    let reopened = parse(&a.doc.to_string())?;
    let api = prompt::compile(&reopened, &a.catalog)?;
    let data: V = serde_json::from_str(text(&api["1"]["inputs"]["selection_data"]))?;
    assert_eq!(data["selections"][0]["post_id"], "101");
    assert_eq!(reopened["nodes"][0]["inputs"], old["nodes"][0]["inputs"]);
    a.history(false);
    assert_eq!(a.doc, old);
    println!("board_draw_picker empty=blocked add=ok reopened=ok undo=ok submitted=0");
    Ok(())
}

/// 在真实排队回执上检查连续两次提交。文本和像素都必须属于本次被选中的条目。
#[test]
#[ignore = "仅在项目专用 CPU 图库服务显式执行"]
fn board_draw_batch() -> Result<()> {
    ensure!(
        std::env::var("BETTER_CUI_TEST_SERVER").as_deref() == Ok(BASE),
        "需要专用测试服务"
    );
    let cat = backend::catalog(BASE)?;
    ensure!(
        cat[CLASS]["python_module"] == "custom_nodes.better_board_fixture",
        "需要隔离图库"
    );
    verify_draw_batch(parse(include_str!("../../examples/board-draw.json"))?, cat)
}

fn verify_draw_batch(original: V, cat: V) -> Result<()> {
    let ctx = Context::default();
    let mut a = App::new(original.clone(), None, BASE.into());
    a.event(&ctx, Event::Catalog(cat));
    let raw = &original["nodes"][0]["widgets_values"][4];
    let data: V = serde_json::from_str(text(raw))?;
    let before = prompt::compile(&a.doc, &a.catalog)?;
    assert_eq!(before, prompt::compile(&a.doc, &a.catalog)?);
    assert_eq!(a.doc, original);
    a.repeats = 2;
    a.start(true);
    let mut queued = vec![];
    let mut pixels = std::collections::BTreeMap::new();
    let mut lines = std::collections::BTreeMap::new();
    while a.working() {
        let e = a.rx.recv_timeout(Duration::from_secs(25))?;
        if let Event::Run(seq, ev) = &e {
            match ev.as_ref() {
                Event::Queued(id) => queued.push(id.clone()),
                Event::Output(id, img, _, _) if id == "2" => {
                    assert_eq!(img.resolution(), [64, 48]);
                    pixels.insert(*seq, img.pixels()[0]);
                }
                Event::Text(id, s) if id == "3" => {
                    lines.insert(*seq, s.clone());
                }
                _ => {}
            }
        }
        a.event(&ctx, e);
    }
    assert_eq!(queued.len(), 2, "{}", a.status);
    assert_ne!(queued[0], queued[1]);
    assert_eq!(pixels.len(), 2, "{}", a.status);
    assert_eq!(pixels[&1], C::from_rgb(75, 150, 100));
    assert_eq!(pixels[&2], C::from_rgb(80, 141, 204));
    assert_eq!(lines[&1], data["selections"][1]["prompt"]);
    assert_eq!(lines[&2], data["selections"][0]["prompt"]);
    let n = &a.doc["nodes"][0];
    assert_eq!(n["widgets_values"][2], 44);
    assert_eq!(n["widgets_values_named"]["seed"], 44);
    assert_eq!(&n["widgets_values"][4], raw);
    a.job_action(jobs::Action::Restore(queued[0].clone()));
    while a.working() {
        let e = a.rx.recv_timeout(Duration::from_secs(15))?;
        a.event(&ctx, e);
    }
    assert_eq!(a.doc, original, "{}", a.status);
    assert_eq!(prompt::compile(&a.doc, &a.catalog)?, before);
    assert_eq!(a.serial, 2);
    println!(
        "board_draw_batch submitted=2 sampled=2,1 seeds=42,43 next=44 rgb=match text=match history=match candidates=unchanged"
    );
    Ok(())
}

/// 按键和鼠标使用与原生窗口相同的事件。测试词只交给已核对的隔离插件，
/// 选择候选时绝不自动请求帖子或写工作流。
#[test]
fn gallery_hint_pointer_and_keyboard() -> Result<()> {
    use egui::{Event as Input, ImeEvent, Modifiers};
    if std::env::var("BETTER_CUI_TEST_SERVER").as_deref() != Ok(BASE) {
        return Ok(());
    }
    let (ctx, mut a) = setup()?;
    let cat = backend::catalog(BASE)?;
    ensure!(
        cat[crate::board::CLASS]["python_module"] == "custom_nodes.better_board_fixture",
        "测试服务不匹配"
    );
    let before = a.doc.clone();
    a.event(&ctx, Event::Catalog(cat));
    a.open_board(0, 0);
    fn state(a: &App) -> (&str, usize, bool, bool, bool) {
        a.board_dialog
            .as_ref()
            .expect("选图器已关闭")
            .picker
            .hint_state()
    }
    let wait = |app: &mut App| -> Result<()> {
        let start = std::time::Instant::now();
        while state(app).2 {
            ensure!(start.elapsed().as_secs() < 6, "标签提示超时");
            std::thread::sleep(Duration::from_millis(10));
            tick(&ctx, app, vec![]);
        }
        Ok(())
    };
    let key = |app: &mut App, key: Key| {
        let event = |pressed| Input::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        tick(&ctx, app, vec![event(true)]);
        tick(&ctx, app, vec![event(false)]);
    };
    click(&ctx, &mut a, "输入标签…", 280.);
    tick(&ctx, &mut a, vec![Input::Text("slow".into())]);
    assert_eq!(state(&a), ("slow", 0, false, false, false));
    click(&ctx, &mut a, "标签补全", 280.);
    click(&ctx, &mut a, "slow", 280.);
    key(&mut a, Key::End);
    tick(&ctx, &mut a, vec![Input::Text(", slow".into())]);
    assert!(state(&a).2);
    std::thread::sleep(Duration::from_millis(240));
    tick(&ctx, &mut a, vec![]);
    tick(&ctx, &mut a, vec![Input::Text(", ".into())]);
    let preedit = |s: &str| {
        Input::Ime(ImeEvent::Preedit {
            text: s.into(),
            active_range_chars: None,
        })
    };
    tick(&ctx, &mut a, vec![preedit("lantian")]);
    tick(
        &ctx,
        &mut a,
        vec![preedit(""), Input::Ime(ImeEvent::Commit("蓝天".into()))],
    );
    wait(&mut a)?;
    assert_eq!(state(&a), ("slow, slow, 蓝天", 2, false, false, false));
    key(&mut a, Key::ArrowUp);
    key(&mut a, Key::ArrowDown);
    key(&mut a, Key::Enter);
    assert_eq!(
        state(&a),
        ("slow, slow, blue sky, ", 0, false, false, false)
    );
    tick(&ctx, &mut a, vec![Input::Text("tre".into())]);
    wait(&mut a)?;
    // 离屏回放使用独立字体纹理。仅在显式指定新路径时保存合成示例。
    if let Some(path) = std::env::var_os("BETTER_CUI_HINT_SCREEN") {
        let path = PathBuf::from(path);
        ensure!(!path.exists(), "截图路径已存在");
        let mut cpu = crate::native::Cpu::new();
        // 独立上下文先注册模态框和输入框；空白上下文会在首帧清除
        // 未注册控件的焦点。只移交合成搜索框状态，不复制测试画布纹理。
        let (_, mut warm) = setup()?;
        warm.open_board(0, 0);
        cpu.snapshot(&mut warm, None)?;
        let id = egui::Id::unique("gallery-tag-input");
        egui::TextEdit::load_state(&ctx, id)
            .context("缺少补全框状态")?
            .store(&cpu.ctx, id);
        cpu.ctx.memory_mut(|m| m.request_focus(id));
        #[cfg(all(windows, feature = "metrics"))]
        let mut meter = crate::metrics::Meter::new()?;
        for i in 0..8 {
            cpu.snapshot(&mut a, (i == 7).then_some(path.as_path()))?;
            assert_eq!(state(&a).1, 2);
            #[cfg(all(windows, feature = "metrics"))]
            meter.sample()?;
        }
        #[cfg(all(windows, feature = "metrics"))]
        meter.report()?;
    }
    click(&ctx, &mut a, "tree_(leaf)", 250.);
    assert_eq!(
        state(&a),
        (
            r"slow, slow, blue sky, tree \(leaf\), ",
            0,
            false,
            false,
            false
        )
    );
    tick(&ctx, &mut a, vec![Input::Text("err".into())]);
    wait(&mut a)?;
    assert!(state(&a).3);
    key(&mut a, Key::Escape);
    assert!(!state(&a).3);
    key(&mut a, Key::Escape);
    assert!(a.board_dialog.is_none() && a.undo.is_empty() && a.doc == before);
    println!(
        "gallery_hints opt_in=ok stale=ignored ime=ok keys=ok pointer=ok error=ok cancelled=ok image_search=0"
    );
    Ok(())
}

/// 只读入条件不会触发搜索。单独保存不应顺带替换列表、种子或随机模式。
#[test]
fn gallery_settings_draft_undo() -> Result<()> {
    let (ctx, mut a) = random_case(true)?;
    let node = &mut a.doc["nodes"][0];
    node["widgets_values"][6] = json!("blue sky");
    node["widgets_values"][8] = json!("artist,copyright,character,general");
    prompt::sync_named(node, &a.catalog[CLASS]);
    let before = a.doc.clone();
    click(&ctx, &mut a, "搜索抽取候选", 1100.);
    let state = |a: &App| {
        let (s, _, _, _, active) = a.board_dialog.as_ref().unwrap().picker.hint_state();
        (s.to_owned(), active)
    };
    assert_eq!(state(&a), ("".into(), false));
    click(&ctx, &mut a, "载入节点条件", 250.);
    assert_eq!(state(&a), ("blue sky".into(), false));
    click(&ctx, &mut a, "画师", 250.);
    assert_eq!(a.doc, before);
    click(&ctx, &mut a, "保存搜索条件", 250.);
    let mut expected = before.clone();
    expected["nodes"][0]["widgets_values"][8] = json!("copyright,character,general");
    prompt::sync_named(&mut expected["nodes"][0], &a.catalog[CLASS]);
    assert_eq!(a.doc, expected, "{}", a.status);
    a.history(false);
    assert_eq!(a.doc, before);
    Ok(())
}

/// 从没有候选的扩展节点开始，使用本地合成查询。回读原件另有离线测试，
/// 此处明确限定服务、测试文件和查询，避免用户站点或文件参与执行。
#[test]
#[ignore = "只在专用合成图库执行"]
fn gallery_query_to_batch() -> Result<()> {
    ensure!(
        std::env::var("BETTER_CUI_TEST_SERVER").as_deref() == Ok(BASE),
        "需要专用测试服务"
    );
    let cat = backend::catalog(BASE)?;
    ensure!(
        cat[CLASS]["python_module"] == "custom_nodes.better_board_fixture",
        "需要隔离图库"
    );
    for count in [3, 1] {
        let (ctx, mut a) = random_case(false)?;
        a.event(&ctx, Event::Catalog(cat.clone()));
        let n = &mut a.doc["nodes"][0];
        n["widgets_values"][1] = json!(count);
        n["widgets_values"][3] = json!("increment");
        n["widgets_values"][6] = json!(r"blue sky, tree \(leaf\)");
        n["widgets_values"][8] = json!("copyright,character,general");
        prompt::sync_named(n, &a.catalog[CLASS]);
        let old = a.doc.clone();
        click(&ctx, &mut a, "搜索抽取候选", 1100.);
        click(&ctx, &mut a, "载入节点条件", 250.);
        click(&ctx, &mut a, "搜索图片", 250.);
        let start = std::time::Instant::now();
        while !a
            .board_dialog
            .as_ref()
            .context("选图器关闭")?
            .picker
            .ready()
        {
            ensure!(start.elapsed().as_secs() < 8, "等候缩略图超时");
            std::thread::sleep(Duration::from_millis(10));
            tick(&ctx, &mut a, vec![]);
        }
        click(&ctx, &mut a, "#101", 250.);
        click(&ctx, &mut a, "用本页替换抽取候选", 250.);
        assert!(a.doc == old && a.board_dialog.is_some());
        click(&ctx, &mut a, "清空待选", 250.);
        click(&ctx, &mut a, "用本页替换抽取候选", 250.);
        if count > 2 {
            assert!(a.doc == old && a.board_dialog.is_some() && a.undo.is_empty());
            continue;
        }
        assert!(
            a.board_dialog.is_none() && a.undo.len() == 1,
            "{}",
            a.status
        );
        let reopened = parse(&a.doc.to_string())?;
        let n = &reopened["nodes"][0];
        assert_eq!(
            n["widgets_values_named"]["selection_data"],
            n["widgets_values"][4]
        );
        assert_eq!(n["widgets_values"][6], old["nodes"][0]["widgets_values"][6]);
        assert_eq!(reopened["links"], old["links"]);
        let data: V = serde_json::from_str(text(&n["widgets_values"][4]))?;
        assert_eq!(data["selections"][0]["prompt"], "test series, blue sky");
        assert_eq!(
            data["selections"][1]["prompt"],
            r"test series, tree \(leaf\)"
        );
        a.history(false);
        assert_eq!(a.doc, old);
        verify_draw_batch(reopened, cat.clone())?;
    }
    println!("gallery_query_to_batch selected_guard=ok insufficient=blocked undo=ok restored=ok");
    Ok(())
}

/// 只用本地声明，覆盖取消、离线目录、停用、失效文档和优先运行。
#[test]
fn gallery_run_guards() -> Result<()> {
    let (ctx, mut a) = random_case(true)?;
    let before = a.doc.clone();
    a.enqueue(true);
    ensure!(
        a.board_dialog.is_some() && a.serial == 0 && !a.working(),
        "不应提前排队"
    );
    assert!(!a.board_dialog.as_ref().unwrap().picker.hint_state().4);
    click(&ctx, &mut a, "确认抽取并运行", 0.);
    assert!(a.board_dialog.is_some() && a.serial == 0);
    click(&ctx, &mut a, "取消运行", 0.);
    assert!(a.board_dialog.is_none() && a.doc == before && a.undo.is_empty());
    a.enqueue(false);
    a.doc["nodes"][1]["title"] = json!("并发修改");
    tick(&ctx, &mut a, vec![]);
    assert!(a.board_dialog.is_none() && a.serial == 0);
    a.doc = before.clone();
    a.enqueue(false);
    a.base = "http://127.0.0.1:1".into();
    tick(&ctx, &mut a, vec![]);
    assert!(a.board_dialog.is_none() && a.serial == 0);
    a.doc["nodes"][0]["mode"] = json!(2);
    assert!(!a.offer_board_run(false, &[])?);
    a.doc = before;
    a.reconnect = Some(BASE.into());
    assert!(a.offer_board_run(false, &[]).is_err());
    assert!(a.board_dialog.is_none() && a.serial == 0);
    println!("gallery_run_guards cancel=ok disabled=ok stale=ok offline=ok submitted=0");
    Ok(())
}

/// 合成查询通过真实选图器发给项目测试插件。不会触碰用户保存的搜索条件。
fn run_fixture(ctx: &Context, a: &mut App) -> Result<()> {
    click(ctx, a, "搜索图片", 240.);
    let start = std::time::Instant::now();
    while !a
        .board_dialog
        .as_ref()
        .context("抽取窗口已关闭")?
        .picker
        .ready()
    {
        ensure!(start.elapsed().as_secs() < 10, "等待图库超时");
        std::thread::sleep(Duration::from_millis(10));
        tick(ctx, a, vec![]);
    }
    Ok(())
}

#[test]
#[ignore = "只在项目隔离图库执行合成输入"]
fn gallery_run_temporary_batch() -> Result<()> {
    ensure!(
        std::env::var("BETTER_CUI_TEST_SERVER").as_deref() == Ok(BASE),
        "需要隔离环境"
    );
    let cat = backend::catalog(BASE)?;
    ensure!(
        cat[CLASS]["python_module"] == "custom_nodes.better_board_fixture",
        "需要固定测试图库"
    );
    let (ctx, mut a) = random_case(false)?;
    let n = &mut a.doc["nodes"][0];
    n["widgets_values"][1] = json!(1);
    n["widgets_values"][3] = json!("increment");
    n["widgets_values"][6] = json!(r"blue sky, tree \(leaf\)");
    n["widgets_values"][8] = json!("copyright,character,general");
    prompt::sync_named(n, &cat[CLASS]);
    let original = a.doc.clone();
    a.catalog = V::Null;
    a.repeats = 2;
    a.start(true);
    // 冷启动的首轮只查节点目录。编译失败后打开草稿，不收到任何排队 ID。
    while a.working() {
        let event = a.rx.recv_timeout(Duration::from_secs(20))?;
        if let Event::Run(_, ev) = &event {
            ensure!(!matches!(ev.as_ref(), Event::Queued(_)), "提前提交");
        }
        a.event(&ctx, event);
    }
    assert!(a.board_dialog.is_some(), "{}", a.status);
    assert!(!a.board_dialog.as_ref().unwrap().picker.hint_state().4);
    assert_eq!(a.doc, original);
    run_fixture(&ctx, &mut a)?;
    click(&ctx, &mut a, "取消运行", 0.);
    assert!(a.board_dialog.is_none() && a.undo.is_empty() && a.doc == original);
    // 第二次已有目录，确认之前连提交序号都不应再分配。
    let serial = a.serial;
    a.enqueue(true);
    run_fixture(&ctx, &mut a)?;
    let _ = text_control(&ctx, &mut a, "首轮 1  ·  #102", 0.);
    assert_eq!(a.serial, serial);
    click(&ctx, &mut a, "确认抽取并运行", 0.);
    assert!(a.board_dialog.is_none() && a.busy, "{}", a.status);
    assert!(
        a.submitting
            .as_ref()
            .is_some_and(|b| b.front && b.doc == original && b.pages.len() == 1)
    );
    let mut ids = vec![];
    let mut colors = BTreeMap::new();
    let mut prompts = BTreeMap::new();
    while a.working() {
        let e = a.rx.recv_timeout(Duration::from_secs(25))?;
        if let Event::Run(seq, ev) = &e {
            match ev.as_ref() {
                Event::Queued(id) => ids.push(id.clone()),
                Event::Output(id, img, _, _) if id == "2" => {
                    assert_eq!(img.resolution(), [64, 48]);
                    colors.insert(*seq, img.pixels()[0]);
                }
                Event::Text(id, t) if id == "3" => {
                    prompts.insert(*seq, t.clone());
                }
                _ => {}
            }
        }
        a.event(&ctx, e);
    }
    assert_eq!(ids.len(), 2, "{}", a.status);
    assert_eq!(colors[&(serial + 1)], C::from_rgb(75, 150, 100));
    assert_eq!(colors[&(serial + 2)], C::from_rgb(80, 141, 204));
    assert_eq!(prompts[&(serial + 1)], r"test series, tree \(leaf\)");
    assert_eq!(prompts[&(serial + 2)], "test series, blue sky");
    let mut expected = original.clone();
    expected["nodes"][0]["widgets_values"][2] = json!(44);
    expected["nodes"][0]["widgets_values_named"]["seed"] = json!(44);
    assert_eq!(a.doc, expected);
    // 历史应回到独立、可重复编译的候选快照；不再依赖上一次搜索的网络结果。
    for (i, id) in ids.into_iter().enumerate() {
        a.job_action(jobs::Action::Restore(id));
        while a.working() {
            let e = a.rx.recv_timeout(Duration::from_secs(20))?;
            a.event(&ctx, e);
        }
        let node = &a.doc["nodes"][0];
        assert!(crate::board::draw::requested(node));
        assert_eq!(node["widgets_values"][2], 42 + i);
        let list_data: V = serde_json::from_str(text(&node["widgets_values"][4]))?;
        assert_eq!(list(&list_data["selections"]).len(), 2);
        let api = prompt::compile(&a.doc, &cat)?;
        let picked: V = serde_json::from_str(text(&api["1"]["inputs"]["selection_data"]))?;
        assert_eq!(
            picked["selections"][0]["post_id"],
            if i == 0 { "102" } else { "101" }
        );
    }
    println!(
        "gallery_run_batch cold=offered paused=ok front=true submitted=2 seed=42,43 next=44 selected=102,101 rgb=match prompts=match original=seed_only histories=2"
    );
    Ok(())
}

/// 两个扩展图库必须全部确认才能排队。第二项数量超出合成页时，
/// 既不能提交第一项，也不能在取消后把它留在画布或撤销栈里。
#[test]
fn gallery_run_multiple_cancel_and_incomplete() -> Result<()> {
    if std::env::var("BETTER_CUI_TEST_SERVER").as_deref() != Ok(BASE) {
        return Ok(());
    }
    let cat = backend::catalog(BASE)?;
    ensure!(
        cat[CLASS]["python_module"] == "custom_nodes.better_board_fixture",
        "需要固定测试图库"
    );
    let (ctx, mut a) = random_case(false)?;
    let n = &mut a.doc["nodes"][0];
    n["widgets_values"][1] = json!(1);
    n["widgets_values"][6] = json!(r"blue sky, tree \(leaf\)");
    n["widgets_values"][8] = json!("copyright,character,general");
    prompt::sync_named(n, &cat[CLASS]);
    let mut other = n.clone();
    other["id"] = json!(777);
    other["pos"] = json!([1300, 0]);
    for op in other["outputs"].as_array_mut().unwrap() {
        op["links"] = V::Null;
    }
    other["widgets_values"][1] = json!(3);
    prompt::sync_named(&mut other, &cat[CLASS]);
    a.doc["nodes"].as_array_mut().unwrap().push(other);
    a.event(&ctx, Event::Catalog(cat));
    let original = a.doc.clone();
    a.enqueue(false);
    run_fixture(&ctx, &mut a)?;
    click(&ctx, &mut a, "确认本页，继续下一节点", 0.);
    assert!(a.serial == 0 && a.doc == original);
    run_fixture(&ctx, &mut a)?;
    click(&ctx, &mut a, "确认抽取并运行", 0.);
    assert!(a.board_dialog.is_some() && a.serial == 0 && !a.working());
    click(&ctx, &mut a, "取消运行", 0.);
    assert!(a.board_dialog.is_none() && a.doc == original && a.undo.is_empty());
    println!("gallery_run_multiple confirmed=1 insufficient=blocked cancel=ok submitted=0");
    Ok(())
}

/// 离线快照只允许使用原列表。菜单取消和确认均不启动搜索，也不排队。
#[test]
fn gallery_api_offline_confirm_and_undo() -> Result<()> {
    let (ctx, mut a) = random_case(true)?;
    a.reconnect = Some(std::mem::take(&mut a.base));
    // random_case 只提供图库声明。补上样本的两个输出，验证转为固定版后
    // 原连线仍向下游提供图片与提示词。
    for class in ["PreviewImage", "PreviewAny"] {
        a.catalog[class] = json!({"output_node":true,"input":{"required":{}}});
    }
    let old = a.doc.clone();
    click(&ctx, &mut a, "用已有列表转为固定版", 1100.);
    click(&ctx, &mut a, "取消", 900.);
    assert!(a.doc == old && a.undo.is_empty() && a.board_dialog.is_none());
    click(&ctx, &mut a, "用已有列表转为固定版", 1100.);
    click(&ctx, &mut a, "确认转换", 900.);
    let node = &a.doc["nodes"][0];
    assert_eq!(list(&node["inputs"]).len(), 2);
    assert_eq!(
        node["widgets_values"][0],
        old["nodes"][0]["widgets_values"][4]
    );
    assert_eq!(
        node["widgets_values"][1],
        old["nodes"][0]["widgets_values"][5]
    );
    assert_eq!(list(&node["widgets_values"]).len(), 3);
    assert!(a.undo.len() == 1 && a.board_dialog.is_none() && a.runs.is_empty() && !a.busy);
    verify_links(&a.doc)?;
    let api = prompt::compile(&a.doc, &a.catalog)?;
    assert_eq!(
        api["1"]["inputs"]["selection_data"],
        old["nodes"][0]["widgets_values"][4]
    );
    a.history(false);
    assert_eq!(a.doc, old);
    Ok(())
}
