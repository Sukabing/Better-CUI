//! 旧版控件的值和接线必须一起验证。只使用合成文档排队，本机工作流仅检查内存副本。
use super::*;
use crate::loop_video::*;
const CYCLE: &str = include_str!("../../examples/loop-video.json");
const PROBE: &str = include_str!("../../scripts/compat/loop-probe.json");

#[test]
fn loop_video_time_and_connected_values() -> Result<()> {
    let mut doc = parse(CYCLE)?;
    for (i, expected) in [(3, "48.00 fps"), (5, "56 帧")] {
        let n = &mut doc["nodes"][i];
        let keys = prompt::names(n, offline(n).unwrap());
        assert!(
            summary(n, &keys, &n["widgets_values"])
                .unwrap()
                .contains(expected)
        );
        if i == 5 {
            n["widgets_values"][1] = json!(23);
            assert!(
                summary(n, &keys, &n["widgets_values"])
                    .unwrap()
                    .contains("73 帧")
            );
            n["widgets_values"][1] = json!(u64::MAX);
            assert!(summary(n, &keys, &n["widgets_values"]).is_none());
            n["widgets_values"][1] = json!(22);
        }
        let key = if i == 3 { "fps" } else { "length" };
        n["inputs"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|p| p["name"] == key)
            .unwrap()["link"] = json!(50);
        assert!(summary(n, &keys, &n["widgets_values"]).is_none());
    }
    // 原始两项布局在未编辑时保留，在线或离线可以看到新增的可选项。
    let doc = parse(PROBE)?;
    let n = &doc["nodes"][1];
    let m = offline(n).unwrap();
    let keys = prompt::names(n, m);
    assert_eq!(
        prompt::effective_values(n, m, &keys).as_ref(),
        &json!([1, 1, true])
    );
    assert_eq!(n["widgets_values"], json!([1, 1]));
    Ok(())
}

fn check_repair(n: &V) -> Result<()> {
    let m = offline(n).context("无法识别旧时间线")?;
    let keys = prompt::names(n, m);
    assert_eq!(
        keys,
        [
            "fps",
            "timeline",
            "seed",
            "control_after_generate",
            "steps",
            "cfg"
        ]
    );
    let mut app = App::new(
        json!({"nodes":[n],"links":[],"version":0.4}),
        None,
        String::new(),
    );
    let before = app.doc.clone();
    let fixed = repair(n).context("未发现错位")?;
    app.apply_widgets(0, fixed, &keys)?;
    let after = &app.doc["nodes"][0];
    assert!(!invalid(after) && repair(after).is_none());
    assert!(after["inputs"] == n["inputs"]);
    for i in [1, 2, 4, 5] {
        assert!(after["widgets_values"][i] == n["widgets_values"][i]);
    }
    for (i, k) in keys.iter().enumerate() {
        assert!(after["widgets_values"][i] == after["widgets_values_named"][k]);
    }
    app.history(false);
    assert!(before == app.doc);
    app.history(true);
    assert!(!invalid(&app.doc["nodes"][0]));
    Ok(())
}

#[test]
fn loop_video_timeline_repair() -> Result<()> {
    let mut n = json!({"id":1,"type":TIMELINE,"inputs":[],"widgets_values":["old","0-3: rain\ntext\n3-5.2: river",25,4.5,25,4.5],
        "widgets_values_named":{"fps":"old","timeline":"","seed":25,"control_after_generate":4.5,"steps":25,"cfg":4.5}});
    check_repair(&n)?;
    let mut m = offline(&n).unwrap().clone();
    let keys = prompt::names(&n, &m);
    assert!(
        summary(&n, &keys, &n["widgets_values"])
            .unwrap()
            .contains("5.20")
    );
    m["output_node"] = json!(true);
    let catalog = json!({(TIMELINE):m});
    let mut doc = json!({"nodes":[n],"links":[],"version":0.4});
    assert_eq!(crate::compat::Report::scan(&doc, &catalog).incompatible, 1);
    assert!(
        prompt::compile(&doc, &catalog)
            .unwrap_err()
            .to_string()
            .contains(INVALID)
    );
    doc["nodes"][0] = repair(&n).unwrap();
    let api = prompt::compile(&doc, &catalog)?;
    assert_eq!(api["1"]["inputs"]["fps"], 24.);
    assert_eq!(api["1"]["inputs"]["cfg"], 4.5);
    assert!(api["1"]["inputs"].get("control_after_generate").is_none());
    n["widgets_values"].as_array_mut().unwrap().push(json!(17));
    assert!(repair(&n).is_none());
    Ok(())
}

#[test]
#[ignore = "需要独立的 Loop、RIFE 4.9 与校准模型服务"]
fn loop_video_upstream() -> Result<()> {
    let base = std::env::var("BETTER_CUI_TEST_SERVER")?;
    ensure!(base == "http://127.0.0.1:18189", "需要隔离服务");
    let m = backend::catalog(&base)?;
    fixture(&m)?;
    let mut fresh = json!({});
    for name in CLASSES {
        let n = prompt::create(name, &m[name], [0., 0.]);
        let inputs: Vec<_> = list(&n["inputs"])
            .iter()
            .map(|p| text(&p["name"]))
            .collect();
        let widgets: Vec<_> = prompt::names(&n, &m[name])
            .iter()
            .zip(list(&n["widgets_values"]))
            .map(|(k, v)| json!([k, v]))
            .collect();
        let off = offline(&n).context("缺少离线声明")?;
        assert_eq!(prompt::create(name, off, [0., 0.]), n);
        fresh[name] = json!([inputs, widgets]);
    }
    std::fs::write("target/mt-defaults.json", serde_json::to_vec(&fresh)?)?;
    if let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") {
        let (mut nodes, mut wired, mut repairs, mut loaded) = (0, 0, 0, 0);
        for entry in std::fs::read_dir(dir)? {
            let f = entry?;
            if !f.file_type()?.is_file()
                || !f
                    .path()
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let doc = load(&f.path())?;
            for n in list(&doc["nodes"]) {
                if invalid(n) {
                    check_repair(n)?;
                    repairs += 1;
                }
                let class = text(&n["type"]);
                if !CLASSES.contains(&class) {
                    continue;
                }
                let off = offline(n).context("未知本机布局")?;
                let fields = prompt::names(n, off);
                assert_eq!(fields, prompt::names(n, &m[class]));
                if class == REF && !list(&doc["nodes"]).iter().any(|p| p["type"] == PATCH) {
                    continue;
                }
                let api = prompt::compile(&doc, &m)?;
                let args = &api[key(&n["id"])]["inputs"];
                for p in list(&n["inputs"]).iter().filter(|p| !p["link"].is_null()) {
                    assert!(args[text(&p["name"])].is_array());
                    wired += 1;
                }
                if class == PATCH && list(&n["widgets_values"]).len() == 2 {
                    assert!(args["rotate"] == true);
                    loaded += 1;
                }
                nodes += 1;
            }
        }
        println!(
            "loop_local nodes={nodes} linked={wired} appended={loaded} timeline_undo={repairs} submitted=0"
        );
    }
    for link in [0, 3, 4] {
        let (doc, order) = reference_case(link)?;
        let api = prompt::compile(&doc, &m)?;
        let mut text = String::new();
        backend::execute(&base, &doc, &api, |e| {
            if let Event::Text(id, s) = e
                && id == "4"
            {
                text = s;
            }
        })?;
        assert_eq!(text, order);
        std::fs::write(
            format!("target/mt-ref-{link}.json"),
            serde_json::to_vec(&doc)?,
        )?;
        println!("loop_refs disconnected={link} order={text} matched");
    }
    for views in [1, 2] {
        let mut doc = parse(PROBE)?;
        let v = &mut doc["nodes"][1];
        v["widgets_values"][1] = json!(views);
        if views == 2 {
            v["widgets_values"]
                .as_array_mut()
                .unwrap()
                .push(json!(false));
        }
        prompt::sync_named(v, &m[PATCH]);
        let api = prompt::compile(&doc, &m)?;
        let mut frames = vec![];
        let mut report = String::new();
        let mut duration = 0.;
        backend::execute(&base, &doc, &api, |e| match e {
            Event::Output(id, img, orig, _) if id == "6" => {
                assert!(img.resolution()[0] > 0);
                duration = orig.media.unwrap().seconds;
            }
            Event::Output(id, img, _, _) if id == "5" => frames.push(img),
            Event::Text(id, t) if id == "7" => report = t,
            _ => {}
        })?;
        assert_eq!(
            report,
            format!(
                "calls={views} padded=22 rotate={}",
                if views == 1 { "True" } else { "False" }
            )
        );
        assert_eq!(frames.len(), 34);
        // 每组 17 帧的展开因子是 [1,4,4,4,4]。用帧编号检查起点、尾部和完整周期。
        for (i, img) in frames.iter().enumerate() {
            let code = i / 17 * 5 + (i % 17).div_ceil(4);
            assert_eq!(img.resolution(), [64, 48]);
            assert!(
                img.pixels()
                    .iter()
                    .all(|p| p.r().abs_diff((code * 255 / 10) as u8) <= 1)
            );
        }
        assert!(
            (duration - 1.425).abs() < 0.002,
            "audio duration {duration}"
        );
        let rgb: Vec<_> = frames
            .iter()
            .flat_map(|im| im.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]))
            .collect();
        std::fs::write(format!("target/mt-probe-{views}.rgb"), rgb)?;
        println!("loop_decode views={views} frames=34 phase=match audio_seconds={duration}");
    }
    for factor in [2, 3] {
        let mut doc = parse(CYCLE)?;
        let n = &mut doc["nodes"][3];
        n["widgets_values"][1] = json!(factor);
        prompt::sync_named(n, &m[INTERP]);
        let api = prompt::compile(&doc, &m)?;
        let mut frames = Vec::new();
        let mut fps = String::new();
        let mut start = None;
        backend::execute(&base, &doc, &api, |e| match e {
            Event::Output(id, img, _, _) if id == "5" => frames.push(img),
            Event::Output(id, img, _, _) if id == "8" => start = Some(img),
            Event::Text(id, t) if id == "9" => fps = t,
            _ => {}
        })?;
        assert_eq!(fps.parse::<f64>()?, (24 * factor) as f64);
        assert_eq!(frames.len(), 2 * factor);
        assert!(frames[0].pixels() == start.unwrap().pixels());
        assert_eq!(frames[0].pixels()[0], C::from_rgb(23, 53, 89));
        assert_eq!(frames[factor].pixels()[0], C::from_rgb(242, 146, 103));
        for i in 0..frames.len() {
            assert!(frames[i].pixels() != frames[(i + 1) % frames.len()].pixels());
        }
        let rgb: Vec<_> = frames
            .iter()
            .flat_map(|im| im.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]))
            .collect();
        std::fs::write(format!("target/mt-cycle-{factor}.rgb"), rgb)?;
        println!(
            "loop_interpolate factor={factor} frames={} fps={fps} seam=distinct",
            frames.len()
        );
    }
    Ok(())
}

/// 只断视频 0 时，视频 1 与它的伴音都必须保持尾号 1。若只断开视频 1，
/// 原伴音仍在文档中，但不应被列为独立音频。三种状态都交给核心节点实测。
fn reference_case(link: usize) -> Result<(V, &'static str)> {
    let mut doc = parse(include_str!("../../scripts/compat/loop-refs.json"))?;
    let before = doc.clone();
    if link != 0 {
        disconnect(&mut doc, &json!(link));
        crate::autogrow::after_links(&mut doc, &before, &V::Null);
    }
    let n = &doc["nodes"][1];
    let (labels, unpaired) = references(n);
    assert_eq!(unpaired, usize::from(link == 4));
    let (expected, order) = match link {
        0 => (
            "<Picture 1> <Video 1> <Audio 1> <Video 2> <Audio 2>",
            "image,video,audio,video,audio",
        ),
        3 => (
            "<Picture 1> <Audio 1> <Video 1> <Audio 2>",
            "image,audio,video,audio",
        ),
        4 => ("<Picture 1> <Video 1> <Audio 1>", "image,video,audio"),
        _ => unreachable!(),
    };
    assert_eq!(labels.join(" "), expected);
    let track = list(&n["inputs"]).iter().find(|p| p["link"] == 5).unwrap();
    assert_eq!(track["name"], "ref_video_audios.ref_video_audio_1");
    for edge in list(&doc["links"]).iter().filter(|l| l[3] == 2) {
        assert_eq!(n["inputs"][port(edge, 4)?]["link"], edge[0]);
    }
    Ok((doc, order))
}

#[test]
fn loop_video_preserves_paired_input_numbers() -> Result<()> {
    for link in [0, 3, 4] {
        reference_case(link)?;
    }
    Ok(())
}

// 回归样片有意让旧稿使用 CRLF、现稿使用 LF，故意设置无效策略。
// 点击必须经过原生属性面板，防止按钮只在布局中出现而实际无法命中。
const RECOVERY: &str = include_str!("../../examples/timeline-recovery.json");

/// UI 跳转只读取当前根图校验过的来源。无效旧索引不影响跳转，
/// 但断边、字段冲突、切到同编号子图时都不能再显示原来的来源。
#[test]
fn timeline_rate_source_click_preserves_both_drafts() -> Result<()> {
    use super::tests::{gesture, text_control, tick};
    use super::timeline_recovery::rate_source;
    let mut doc = parse(RECOVERY)?;
    let mut meta = offline(&doc["nodes"][0]).unwrap().clone();
    meta["category"] = json!("Better-CUI/compat");
    meta["output_node"] = json!(true);
    doc["nodes"][0]["inputs"][3]["link"] = json!(7);
    doc["links"] = json!([[7, 92, 0, 1, 3, "FLOAT"]]);
    doc["nodes"].as_array_mut().unwrap().push(json!({
        "id":92,"type":"Rate","pos":[850,100],"size":[200,80],
        "outputs":[{"name":"fps","type":"FLOAT","links":[]}]
    }));
    let mut app = App::new(doc.clone(), None, String::new());
    // 离线控件原本不含执行端口，补齐两个合成节点的 object_info 后再走正式快照入口。
    meta["output"] = json!(["AUDIO"]);
    app.use_snapshot(
        json!({(TIMELINE):meta, "Rate":{"input":{"required":{}},"output":["FLOAT"]}}),
    )?;
    let node = &doc["nodes"][0];
    assert_eq!(rate_source(&app, node).as_deref(), Some("92"));
    app.sub = Some(0);
    assert!(rate_source(&app, node).is_none());
    app.sub = None;
    app.doc["links"][0][4] = json!(4);
    assert!(rate_source(&app, node).is_none());
    app.doc = doc.clone();
    let mut bad = node.clone();
    bad["widgets_values_named"]["timeline"] = json!("unmatched");
    assert!(rate_source(&app, &bad).is_none());
    let ctx = egui::Context::default();
    app.inspect_node("1")?;
    for _ in 0..3 {
        tick(&ctx, &mut app, vec![]);
    }
    let at = text_control(&ctx, &mut app, "查看帧率来源", 1100.);
    gesture(&ctx, &mut app, at, at);
    assert_eq!(app.canvas.selected.last(), Some(&1));
    assert!(app.undo.is_empty() && app.serial == 0);
    assert_eq!(app.doc, doc);
    Ok(())
}

#[test]
fn timeline_recovery_click_and_reopen() -> Result<()> {
    use super::tests::{gesture, text_control, tick};
    for (label, active, spare) in [("使用现稿", 1, 0), ("使用旧稿", 0, 1)] {
        let ctx = egui::Context::default();
        let doc = parse(RECOVERY)?;
        let v = &doc["nodes"][0]["widgets_values"];
        let mut app = App::new(doc.clone(), None, String::new());
        app.inspect_node("1")?;
        for _ in 0..3 {
            tick(&ctx, &mut app, vec![]);
        }
        let at = text_control(&ctx, &mut app, label, 1100.);
        assert_eq!(app.doc, doc);
        gesture(&ctx, &mut app, at, at);
        let repaired = app.doc.clone();
        let n = &repaired["nodes"][0];
        let note = &repaired["nodes"][1];
        assert_eq!(
            n["widgets_values"],
            json!([24., v[active], 42, "fixed", 20, 4.5])
        );
        assert_eq!(n["widgets_values_named"]["timeline"], v[active]);
        assert_eq!(note["type"], "Note");
        assert_eq!(note["widgets_values"][0], v[spare]);
        assert_eq!(note["widgets_values_named"]["text"], v[spare]);
        assert_eq!(note["id"], 2);
        // 仅构造单测用声明，确认备份不进入执行参数。不能当成后端的执行验证。
        let mut meta = offline(n).unwrap().clone();
        meta["output_node"] = json!(true);
        let api = prompt::compile(&repaired, &json!({(TIMELINE):meta}))?;
        assert_eq!(api.as_object().unwrap().len(), 1);
        assert_eq!(api["1"]["inputs"]["timeline"], v[active]);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("out.json");
        save(&repaired, &path)?;
        assert_eq!(load(&path)?, repaired);
        app.history(false);
        assert_eq!(app.doc, doc);
        app.history(true);
        assert_eq!(app.doc, repaired);
        // 仅导出合成图，供隔离的原版前端重开；本机文档测试没有写出路径。
        if std::env::var("BETTER_CUI_DRAFT_EXPORT").as_deref() == Ok("1") {
            let mut file =
                std::fs::File::create_new(format!("target/draft-example-{active}.json"))?;
            serde_json::to_writer(&mut file, &repaired)?;
        }
        println!(
            "timeline_click active={active} note={spare} api_nodes=1 undo=match redo=match reopen=match"
        );
    }
    Ok(())
}

#[test]
fn timeline_recovery_atomic_and_scoped() -> Result<()> {
    use super::timeline_recovery::Choice;
    let mut sub = parse(RECOVERY)?;
    sub["id"] = json!("shared");
    sub["state"] = json!({"lastNodeId":25});
    let mut obstacle = crate::notes::create("Note", [642., 102.]);
    obstacle["id"] = json!(3);
    sub["nodes"].as_array_mut().unwrap().push(obstacle);
    sub["nodes"][0]["inputs"][4]["link"] = json!(5);
    let doc = json!({"nodes":[],"links":[],"definitions":{"subgraphs":[sub]}});
    let mut app = App::new(doc.clone(), None, String::new());
    app.navigate(Some(0));
    assert!(app.recover_timeline(0, Choice::Old).is_err());
    assert_eq!(app.doc, doc);
    assert!(app.undo.is_empty());
    app.recover_timeline(0, Choice::Current)?;
    assert_eq!(app.doc["nodes"], json!([]));
    let g = app.g();
    assert_eq!(g["nodes"][0]["inputs"], sub["nodes"][0]["inputs"]);
    assert_eq!(g["nodes"][2]["id"], 26);
    assert!(
        !crate::canvas::bounds(&g["nodes"][2]).intersects(crate::canvas::bounds(&g["nodes"][1]))
    );
    app.history(false);
    assert_eq!(app.doc, doc);
    // 失败时保留重做历史，即使副本已经有了修复后的参数。
    app.edit()["state"]["lastNodeId"] = json!(u64::MAX);
    let before = app.doc.clone();
    let redo = app.redo.len();
    assert!(app.recover_timeline(0, Choice::Current).is_err());
    assert_eq!(app.redo.len(), redo);
    assert_eq!(app.doc, before);
    Ok(())
}

#[test]
fn timeline_recovery_duplicates_and_limits() -> Result<()> {
    use super::timeline_recovery::Choice;
    for first in [json!(24.), json!(""), json!("0-1: same")] {
        let mut doc = parse(RECOVERY)?;
        let node = &mut doc["nodes"][0];
        node["widgets_values"][0] = first;
        node["widgets_values"][1] = json!("0-1: same");
        prompt::sync_named(node, &V::Null);
        let mut app = App::new(doc, None, String::new());
        app.recover_timeline(0, Choice::Current)?;
        assert_eq!(list(&app.doc["nodes"]).len(), 1);
    }
    assert_eq!(
        spans("0-1: a\r\nextra\n1.2-3.5: b\n4-4: c\n4-inf: d\nbad").collect::<Vec<_>>(),
        [(0., 1.), (1.2, 3.5)]
    );
    let long = "0-1: 一\n".repeat(35000);
    assert_eq!(spans(&long).count(), 0);
    let mut doc = parse(RECOVERY)?;
    doc["nodes"][0]["widgets_values"][0] = json!(long);
    let mut app = App::new(doc, None, String::new());
    app.recover_timeline(0, Choice::Current)?;
    assert_eq!(app.doc["nodes"][1]["widgets_values"][0], long);
    Ok(())
}

/// 本机只读测试。用同一份完整工作流的两个内存副本分别修复，禁止打印正文。
#[test]
fn timeline_recovery_local() -> Result<()> {
    use super::timeline_recovery::Choice;
    let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let (mut files, mut copies) = (0, 0);
    for entry in std::fs::read_dir(dir)? {
        let f = entry?;
        if !f.file_type()?.is_file()
            || !f
                .path()
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        files += 1;
        let doc = load(&f.path())?;
        for (idx, n) in list(&doc["nodes"]).iter().enumerate() {
            let Some(old) = old_draft(n) else { continue };
            let current = text(&n["widgets_values"][1]);
            for (choice, active, spare) in
                [(Choice::Current, current, old), (Choice::Old, old, current)]
            {
                if choice == Choice::Old
                    && list(&n["inputs"])
                        .iter()
                        .any(|p| p["name"] == "timeline" && !p["link"].is_null())
                {
                    continue;
                }
                let mut app = App::new(doc.clone(), None, String::new());
                app.recover_timeline(idx, choice)?;
                let node = &app.g()["nodes"][idx];
                let note = list(&app.g()["nodes"]).last().unwrap();
                ensure!(
                    !invalid(node)
                        && node["widgets_values"][1] == active
                        && node["widgets_values_named"]["timeline"] == active,
                    "正文不匹配"
                );
                ensure!(
                    spare.is_empty()
                        || (note["type"] == "Note" && note["widgets_values"][0] == spare),
                    "备份不匹配"
                );
                ensure!(
                    node["inputs"] == n["inputs"] && app.g()["links"] == doc["links"],
                    "接线改变"
                );
                app.history(false);
                ensure!(app.doc == doc, "撤销不完整");
                copies += 1;
            }
        }
    }
    println!(
        "timeline_local files={files} recovered={copies} text=match links=match undo=match submitted=0"
    );
    Ok(())
}
