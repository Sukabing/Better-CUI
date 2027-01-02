//! 修改仅发生在内存副本。文档正文和角色名都不输出到实际样本日志中。
use super::super::tests::{gesture, text_control, tick};
use super::*;

const DEMO: &str = include_str!("../../../examples/storyboard.json");

fn app() -> Result<App> {
    let mut app = App::new(parse(DEMO)?, None, String::new());
    app.inspect_node("1")?;
    Ok(app)
}

pub(super) fn click(ctx: &egui::Context, app: &mut App, label: &str, x: f32) {
    for _ in 0..3 {
        tick(ctx, app, vec![]);
    }
    let point = text_control(ctx, app, label, x);
    gesture(ctx, app, point, point);
}

#[test]
fn storyboard_omitted_composition_keeps_original_tokens() -> Result<()> {
    let mut app = app()?;
    let node = &mut app.doc["nodes"][0];
    let mut data: V = serde_json::from_str(text(&node["widgets_values"][0]))?;
    data["panels"][0]
        .as_object_mut()
        .unwrap()
        .shift_remove("composition");
    let raw = data.to_string().replacen(
        r#""scene_en":"#,
        r#""legacy":[1.00,3e+5,"\u4E00"],"scene_en":"#,
        1,
    );
    node["widgets_values"][0] = json!(raw);
    node["widgets_values_named"]["json_text"] = json!(raw);
    let original = app.doc.clone();
    let ctx = egui::Context::default();
    click(&ctx, &mut app, "打开分镜编辑", 900.);
    tick(&ctx, &mut app, vec![]);
    let mut editor = app.story.take().context("缺省构图应允许编辑")?;
    assert!(!editor.dirty());
    editor.apply(&mut app)?;
    assert!(app.doc == original && app.undo.is_empty());

    // 编辑场景不补构图。首次填写构图时，未编辑的扩展值仍按原字节保存。
    editor.data["panels"][0]["scene_en"] = json!("evening");
    let body = render(&editor.base, &editor.data, &editor.order)?;
    assert!(
        serde_json::from_str::<V>(&body)?["panels"][0]
            .get("composition")
            .is_none()
    );
    editor.data["panels"][0]["composition"] = json!("detail \"B\"");
    editor.apply(&mut app)?;
    let body = text(&app.doc["nodes"][0]["widgets_values"][0]);
    assert!(body.contains(r#""legacy":[1.00,3e+5,"\u4E00"]"#));
    assert_eq!(serde_json::from_str::<V>(body)?, editor.data);
    assert_eq!(
        body,
        app.doc["nodes"][0]["widgets_values_named"]["json_text"]
    );
    for bad in [V::Null, json!(false), json!([])] {
        editor.data["panels"][0]["composition"] = bad;
        assert!(check(&editor.data).is_err());
    }
    app.history(false);
    assert!(app.doc == original);
    Ok(())
}

#[test]
fn storyboard_no_actor_and_custom_rectangles() -> Result<()> {
    let mut app = app()?;
    let node = &mut app.doc["nodes"][0];
    let mut data: V = serde_json::from_str(text(&node["widgets_values"][0]))?;
    let a = data["characters"][0]["name"].clone();
    let b = data["characters"][1]["name"].clone();
    data["page_no"] = json!(1);
    data["page_summary"] = json!("summary");
    data["panels"] = json!([
        {"actors":"none","scene_en":"garden","title":"first","note":"note"},
        {"actors":[a,b],"scene_en":"street","boxes":[[0,0,0.5,1],[0.5,0,1,1]]}
    ]);
    let body = data.to_string();
    node["widgets_values"][0] = json!(body);
    node["widgets_values_named"]["json_text"] = json!(body);
    let original = app.doc.clone();
    let ctx = egui::Context::default();
    click(&ctx, &mut app, "打开分镜编辑", 900.);
    tick(&ctx, &mut app, vec![]);
    let editor = app.story.as_ref().context("未识别无人物格")?;
    assert!(!editor.dirty() && portable::Draft::new(editor, &app).is_err());
    click(&ctx, &mut app, "改为出场名单", 0.);
    assert_eq!(
        app.story.as_ref().unwrap().data["panels"][0]["actors"],
        json!([])
    );
    assert!(app.doc == original);
    for bad in [
        json!([]),
        json!([[0, 0, 1, 1]]),
        json!([[0, 0, 0, 1], [0, 0, 1, 1]]),
        json!([[0, 0, 1, 1], [0, 0, 1, 1.1]]),
        json!([[false, 0, 1, 1], [0, 0, 1, 1]]),
    ] {
        let mut invalid = data.clone();
        invalid["panels"][1]["boxes"] = bad;
        assert!(check(&invalid).is_err());
    }
    for bad in [json!("None"), json!(""), json!("unknown")] {
        let mut invalid = data.clone();
        invalid["panels"][0]["actors"] = bad;
        assert!(check(&invalid).is_err());
    }
    data["panels"][0]["lines"] = json!([{"speaker":"A","text":"not silent"}]);
    assert!(check(&data).is_err());
    Ok(())
}

#[test]
fn storyboard_pointer_apply_cancel_undo() -> Result<()> {
    let mut app = app()?;
    let doc = app.doc.clone();
    let ctx = egui::Context::default();
    click(&ctx, &mut app, "打开分镜编辑", 900.);
    click(&ctx, &mut app, "下移一格", 0.);
    click(&ctx, &mut app, "返回画布", 950.);
    click(&ctx, &mut app, "放弃并返回", 0.);
    assert!(app.story.is_none() && app.doc == doc && app.undo.is_empty());
    click(&ctx, &mut app, "打开分镜编辑", 900.);
    click(&ctx, &mut app, "阿榛", 350.);
    click(&ctx, &mut app, "下移一格", 0.);
    click(&ctx, &mut app, "整页版式", 950.);
    assert!(
        app.story
            .as_ref()
            .is_some_and(|e| e.layout && e.selected == 1)
    );
    assert_eq!(app.doc, doc);
    click(&ctx, &mut app, "应用到节点", 950.);
    assert!(app.story.is_none());
    assert_eq!(app.undo.len(), 1);
    let node = &app.doc["nodes"][0];
    let value = &node["widgets_values"][0];
    let updated: V = serde_json::from_str(text(value))?;
    assert_eq!(updated["panels"][1]["actors"], json!(["阿澄", "阿榛"]));
    assert!(updated["panels"][1]["lines"][0]["text"].is_string());
    assert_eq!(*value, node["widgets_values_named"]["json_text"]);
    assert_eq!(updated["layout"]["seed"], 9007199254740993_u64);
    assert!(text(value).contains("4.500"));
    let after = app.doc.clone();
    app.history(false);
    assert_eq!(app.doc, doc);
    app.history(true);
    assert_eq!(app.doc, after);
    Ok(())
}

#[test]
fn storyboard_probe_and_actor_limit() -> Result<()> {
    let mut app = app()?;
    let doc = app.doc.clone();
    let ctx = egui::Context::default();
    app.open_story()?;
    let mut layouts = HashSet::new();
    let mut scenes = HashSet::new();
    for frame in 0..12 {
        app.animate(frame as f32);
        let e = app.story.as_ref().unwrap();
        scenes.insert(e.selected);
        layouts.insert(e.layout);
        tick(&ctx, &mut app, vec![]);
    }
    let mut e = app.story.take().unwrap();
    assert_eq!(layouts.len(), 2);
    assert_eq!(scenes.len(), e.order.len());
    assert!(!e.dirty());
    // 名单中可能另有没在角色表内的临时角色。超限时即便绕过按钮，
    // 也不能生成一份自己的编辑器无法再读取的正文。
    e.data["panels"][0]["actors"] = json!(vec!["旁白"; 129]);
    assert!(e.apply(&mut app).is_err());
    assert!(app.doc == doc && app.undo.is_empty());
    Ok(())
}

#[test]
fn storyboard_byte_exact_and_atomic() -> Result<()> {
    let mut app = app()?;
    let before = app.doc.clone();
    let mut e = Editor::new(&app, 0)?;
    e.apply(&mut app)?;
    assert!(app.undo.is_empty() && app.doc == before);
    let original = text(&e.original["widgets_values"][0]);
    let old = serde_json::to_string(&e.data["panels"][0]["lines"][0]["text"])?;
    let line = json!("一行引号 \"光\"\n下一行 😀");
    e.data["panels"][0]["lines"][0]["text"] = line.clone();
    e.numbers[0] = "18446744073709551616".into();
    assert!(e.apply(&mut app).is_err());
    assert!(app.doc == before && app.undo.is_empty());
    e.numbers[0] = u64::MAX.to_string();
    e.apply(&mut app)?;
    let expected = original
        .replace(&old, &serde_json::to_string(&line)?)
        .replace("9007199254740993", &u64::MAX.to_string());
    assert_eq!(text(&app.doc["nodes"][0]["widgets_values"][0]), expected);
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("story.json");
    save(&app.doc, &path)?;
    assert_eq!(load(&path)?, app.doc);
    assert!(e.apply(&mut app).is_err(), "不能覆盖用户在另一处的改动");
    app.history(false);
    assert!(app.doc == before);
    app.edit()["nodes"][0]["inputs"][0]["link"] = json!(123);
    assert!(Editor::new(&app, 0).is_err());
    assert!(e.apply(&mut app).is_err());
    Ok(())
}

#[test]
fn storyboard_unknown_fields_and_invalid_data() -> Result<()> {
    let json = r#"{ "panels":[ { "scene_en": "\u4E00", "other": 1.00 }, {"scene_en":"two","extra":3e+5} ] }"#;
    let mut updated: V = serde_json::from_str(json)?;
    updated["panels"][1]["scene_en"] = json!("三");
    assert_eq!(
        render(json, &updated, &[1, 0])?,
        r#"{ "panels":[ {"scene_en":"三","extra":3e+5}, { "scene_en": "\u4E00", "other": 1.00 } ] }"#
    );
    let mut app = app()?;
    let mut invalid = Editor::new(&app, 0)?.data;
    invalid["characters"][1]["name"] = invalid["characters"][0]["name"].clone();
    assert!(check(&invalid).is_err());
    for body in [String::from("{"), String::from("{}"), " ".repeat(MAX + 1)] {
        app.edit()["nodes"][0]["widgets_values"][0] = json!(body);
        assert!(Editor::new(&app, 0).is_err());
    }
    Ok(())
}

#[test]
fn storyboard_local_roundtrip() -> Result<()> {
    let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
        return Ok(());
    };
    let (mut stories, mut panels, mut actors, mut lines) = (0, 0, 0, 0);
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let doc = load(&path)?;
        for (idx, n) in list(&doc["nodes"])
            .iter()
            .enumerate()
            .filter(|(_, n)| local(n))
        {
            let mut a = App::new(doc.clone(), None, String::new());
            let mut e = Editor::new(&a, idx)?;
            let original = text(&n["widgets_values"][0]);
            ensure!(
                render(original, &e.data, &e.order)? == original,
                "原文无法精确往返"
            );
            let original_scene = serde_json::to_string(&e.data["panels"][0]["scene_en"])?;
            let new_scene = json!("本机内存副本测试");
            e.data["panels"][0]["scene_en"] = new_scene.clone();
            e.apply(&mut a)?;
            let body = text(&a.doc["nodes"][idx]["widgets_values"][0]);
            ensure!(
                body == original.replacen(&original_scene, &serde_json::to_string(&new_scene)?, 1),
                "改到了不相关的字段"
            );
            a.history(false);
            ensure!(a.doc == doc, "撤销未还原文档");
            e.order.reverse();
            e.apply(&mut a)?;
            let copy = Editor::new(&a, idx)?;
            let reversed: Vec<_> = list(&e.data["panels"]).iter().rev().cloned().collect();
            ensure!(
                list(&copy.data["panels"]) == reversed,
                "对白或角色未随分镜移动"
            );
            a.history(false);
            ensure!(a.doc == doc, "分镜撤销失败");
            // 在内存副本上操作实际样本，先复制再增加对白和角色。原有的每格
            // 都必须与来源对应，不能因为顺序变化覆盖其他内容。
            let mut draft = Editor::new(&a, idx)?;
            let old = draft.data.clone();
            draft.restructure(Change::CopyPanel)?;
            draft.restructure(Change::AddLine)?;
            draft.restructure(Change::AddRole("本机分镜回归临时角色".into()))?;
            draft.apply(&mut a)?;
            let result = Editor::new(&a, idx)?;
            ensure!(
                result.data["panels"][0] == old["panels"][0]
                    && list(&result.data["panels"])[2..] == list(&old["panels"])[1..]
                    && list(&result.data["panels"][1]["lines"]).len()
                        == list(&old["panels"][0]["lines"]).len() + 1,
                "本机草稿的分镜增删出错"
            );
            a.history(false);
            ensure!(a.doc == doc, "结构修改撤销失败");
            stories += 1;
            panels += e.order.len();
            actors += list(&e.data["characters"]).len();
            lines += list(&e.data["panels"])
                .iter()
                .map(|v| list(&v["lines"]).len())
                .sum::<usize>();
        }
    }
    println!(
        "story_local stories={stories} panels={panels} characters={actors} lines={lines} original=byte_exact single_field=match reorder=match duplicate_line_role=match undo=match submitted=0"
    );
    Ok(())
}

/// 不借用数组下标推断对象身份。先移动、复制独立草稿，再修改一份，
/// 检查原先的转义和大整数、对白扩展字段以及未提交的版式数字仍在。
#[test]
fn storyboard_structure_raw_preservation() -> Result<()> {
    use Change::*;
    let mut a = app()?;
    let n = &mut a.edit()["nodes"][0];
    let raw = text(&n["widgets_values"][0]).replace(
        r#""speaker": "阿澄""#,
        r#""speaker": "阿澄", "legacy": [1.00,3e+5,"\u4E00",18446744073709551615]"#,
    );
    n["widgets_values"][0] = json!(raw);
    n["widgets_values_named"]["json_text"] = json!(raw);
    let before = a.doc.clone();
    let mut e = Editor::new(&a, 0)?;
    e.order.swap(0, 1);
    e.selected = 1;
    e.numbers[0] = "-".into();
    e.data["panels"][0]["scene_en"] = json!("修改中的场景");
    e.restructure(CopyPanel)?;
    assert_eq!((e.order.len(), e.selected), (4, 2));
    assert_eq!(e.data["panels"][2]["scene_en"], "修改中的场景");
    e.restructure(AddLine)?;
    e.data["panels"][2]["lines"][1]["text"] = json!("阿澄是正文");
    e.restructure(MoveLine(1, 0))?;
    e.restructure(RenameRole("新名字".into()))?;
    assert_eq!(e.data["panels"][2]["lines"][1]["speaker"], "新名字");
    assert_eq!(e.data["panels"][2]["lines"][0]["text"], "阿澄是正文");
    assert_eq!(e.data["panels"][1]["actors"][0], "新名字");
    assert_eq!(list(&e.data["panels"][1]["lines"]).len(), 1);
    assert!(e.restructure(DeleteRole).is_err());
    assert!(e.restructure(RenameRole("阿榛".into())).is_err());
    assert!(e.apply(&mut a).is_err());
    assert_eq!(e.numbers[0], "-");
    assert!(a.doc == before && a.undo.is_empty());
    e.numbers[0] = u64::MAX.to_string();
    e.restructure(AddRole("  新角色  ".into()))?;
    assert_eq!(e.data["characters"][2]["name"], "新角色");
    e.restructure(DeleteRole)?;
    e.apply(&mut a)?;
    let node = &a.doc["nodes"][0];
    let body = text(&node["widgets_values"][0]);
    assert_eq!(
        body.matches(r#"[1.00,3e+5,"\u4E00",18446744073709551615]"#)
            .count(),
        2
    );
    assert!(body.contains("4.500"));
    assert_eq!(body, text(&node["widgets_values_named"]["json_text"]));
    assert_eq!(Editor::new(&a, 0)?.data["layout"]["seed"], u64::MAX);
    assert_eq!(a.undo.len(), 1);
    a.history(false);
    assert_eq!(a.doc, before);
    Ok(())
}

#[test]
fn storyboard_structure_limits_and_conflicts() -> Result<()> {
    use Change::*;
    let mut a = app()?;
    let before = a.doc.clone();
    let mut e = Editor::new(&a, 0)?;
    assert!(e.restructure(AddRole(" ".into())).is_err());
    assert!(e.restructure(AddRole("阿澄".into())).is_err());
    assert!(e.restructure(DeleteLine(5)).is_err());
    assert!(!e.dirty());
    e.data["panels"][1]["actors"] = json!(["未登记"]);
    assert!(e.restructure(RenameRole("未登记".into())).is_err());
    e.selected = 1;
    assert!(e.data["panels"][1].get("lines").is_none());
    e.restructure(AddLine)?;
    assert_eq!(
        e.data["panels"][1]["lines"],
        json!([{"speaker":"","text":""}])
    );
    e.restructure(DeleteLine(0))?;
    e.restructure(DeletePanel)?;
    e.restructure(DeletePanel)?;
    assert_eq!(e.selected, 0);
    assert!(e.restructure(DeletePanel).is_err());
    e.data["panels"][0]["scene_en"] = json!("a".repeat(MAX / 2));
    let data = e.data.clone();
    assert!(e.restructure(CopyPanel).is_err());
    assert_eq!(e.data, data);
    assert_eq!(e.order.len(), 1);
    a.edit()["nodes"][0]["title"] = json!("别处改动");
    assert!(e.apply(&mut a).is_err());
    assert_eq!(
        a.doc["nodes"][0]["widgets_values"],
        before["nodes"][0]["widgets_values"]
    );
    assert!(a.undo.is_empty());
    Ok(())
}

#[test]
fn storyboard_structure_pointer_roundtrip() -> Result<()> {
    let mut a = app()?;
    let original = a.doc.clone();
    let ctx = egui::Context::default();
    a.open_story()?;
    click(&ctx, &mut a, "复制本格", 0.);
    click(&ctx, &mut a, "新增分镜", 0.);
    click(&ctx, &mut a, "新增对白", 300.);
    let e = a.story.as_mut().unwrap();
    assert_eq!((e.order.len(), e.selected), (5, 2));
    assert_eq!(list(&e.data["panels"][2]["lines"]).len(), 1);
    e.role_name = "第三位".into();
    click(&ctx, &mut a, "新增角色", 900.);
    assert_eq!(a.story.as_ref().unwrap().actor, 2);
    click(&ctx, &mut a, "删除本格", 0.);
    click(&ctx, &mut a, "确认删格", 0.);
    assert_eq!(a.story.as_ref().unwrap().order.len(), 4);
    assert_eq!(a.doc, original);
    click(&ctx, &mut a, "应用到节点", 900.);
    assert!(a.story.is_none());
    let e = Editor::new(&a, 0)?;
    assert_eq!(list(&e.data["characters"]).len(), 3);
    assert_eq!(e.data["panels"][0], e.data["panels"][1]);
    assert_eq!(a.undo.len(), 1);
    a.history(false);
    assert_eq!(a.doc, original);
    Ok(())
}

/// PNG 通常没有三个 widget 端口，具名映射也可能被其他工具重新排序。
/// 真实指针提交应只更新正文，不能把正文写入 seed 或回填不存在的插槽。
#[test]
fn compact_page_storyboard_pointer_undo() -> Result<()> {
    let mut doc = parse(DEMO)?;
    let n = &mut doc["nodes"][0];
    n["inputs"] = json!([]);
    n["outputs"].as_array_mut().unwrap().pop();
    n["widgets_values_named"] = json!({
        "seed_override":n["widgets_values"][2], "layout_override":n["widgets_values"][1],
        "json_text":n["widgets_values"][0]
    });
    assert!(crate::multiline::json_page(n));
    let mut wrong = n.clone();
    wrong["outputs"][1]["name"] = json!("SEED");
    assert!(!crate::multiline::json_page(&wrong));
    let mut app = App::new(doc.clone(), None, String::new());
    app.inspect_node("1")?;
    let ctx = egui::Context::default();
    click(&ctx, &mut app, "打开分镜编辑", 900.);
    click(&ctx, &mut app, "下移一格", 0.);
    click(&ctx, &mut app, "应用到节点", 950.);
    let n = &app.doc["nodes"][0];
    assert_eq!(n["inputs"], json!([]));
    assert_ne!(n["widgets_values"][0], doc["nodes"][0]["widgets_values"][0]);
    for (i, (key, _)) in crate::multiline::PAGE_FIELDS.iter().enumerate() {
        assert_eq!(n["widgets_values_named"][*key], n["widgets_values"][i]);
    }
    app.history(false);
    assert_eq!(app.doc, doc);
    Ok(())
}

#[test]
fn storyboard_layout_palette_click_report_undo() -> Result<()> {
    let mut a = app()?;
    let poly = json!([[0., 0.], [1., 0.], [1., 0.3], [0., 0.3]]);
    let page = json!({"id":"test_3","name":"三格","width":1024,"height":1536,
        "panels":[poly,[[0.,0.35],[1.,0.35],[1.,0.65],[0.,0.65]],[[0.,0.7],[1.,0.7],[1.,1.],[0.,1.]]]});
    let mut other = page.clone();
    other["name"] = json!("对照");
    other["id"] = json!("other_3");
    other["name_en"] = json!("Evening Tide");
    a.catalog = json!({"MossJSONPage":{"input":{"required":{"json_text":["STRING",{}],"seed_override":["INT",{}],
        "layout_override":["STRING",{"better_cui_layouts":[page,other],"better_cui_seeded_layout":true}]}}}});
    let before = a.doc.clone();
    let ctx = egui::Context::default();
    a.open_story()?;
    click(&ctx, &mut a, "整页版式", 950.);
    click(&ctx, &mut a, "搜索版式名或 ID", 950.);
    tick(&ctx, &mut a, vec![egui::Event::Text("missing".into())]);
    text_control(&ctx, &mut a, "匹配 0 / 2", 950.);
    for query in ["evening TIDE", "对照", "OTHER_3"] {
        click(&ctx, &mut a, "清空搜索", 950.);
        click(&ctx, &mut a, "搜索版式名或 ID", 950.);
        tick(&ctx, &mut a, vec![egui::Event::Text(query.into())]);
        text_control(&ctx, &mut a, "匹配 1 / 2", 950.);
        assert!(!a.story.as_ref().unwrap().dirty() && a.undo.is_empty());
    }
    click(&ctx, &mut a, "版式 02", 950.);
    click(&ctx, &mut a, "清空搜索", 950.);
    click(&ctx, &mut a, "定位当前", 950.);
    text_control(&ctx, &mut a, "匹配 1 / 2", 950.);
    assert_eq!(
        a.story.as_ref().unwrap().data["layout"]["layout_id"],
        "other_3"
    );
    assert_eq!(a.doc, before);
    click(&ctx, &mut a, "应用到节点", 950.);
    let after: V = serde_json::from_str(text(&a.doc["nodes"][0]["widgets_values"][0]))?;
    assert_eq!(after["layout"]["layout_id"], "other_3");
    assert_eq!(after["layout"]["seed"], 9007199254740993_u64);
    a.history(false);
    assert_eq!(a.doc, before);
    // 只识别从 REPORT 端口来的唯一、同尺寸、同名历史布局。打开时保持原值。
    a.doc["links"] = json!([[9, 1, 6, 2, 0, "STRING"]]);
    a.doc["nodes"][0]["outputs"][6]["links"] = json!([9]);
    a.doc["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":2,"type":"ShowText|pysssss",
        "inputs":[{"link":9}],"widgets_values":["版面=三格 ｜ 1024×1536"]}));
    a.open_story()?;
    assert!(!a.story.as_ref().unwrap().dirty());
    click(&ctx, &mut a, "整页版式", 950.);
    click(&ctx, &mut a, "采用上次报告版式", 950.);
    assert_eq!(
        a.story.as_ref().unwrap().data["layout"]["layout_id"],
        "test_3"
    );
    click(&ctx, &mut a, "按种子选版", 950.);
    assert_eq!(
        a.story.as_ref().unwrap().data["layout"]["layout_id"],
        "seeded:3"
    );
    click(&ctx, &mut a, "按格数生成文字", 950.);
    assert_eq!(
        a.story.as_ref().unwrap().data["layout"]["layout_id"],
        "auto:3"
    );
    Ok(())
}

#[test]
fn storyboard_compat_count_changes_only_matching_modes() -> Result<()> {
    let mut a = app()?;
    a.catalog = json!({"MossJSONPage":{"category":"Better-CUI/compat","input":{"required":{
        "json_text":["STRING",{}],"seed_override":["INT",{}],
        "layout_override":["STRING",{"better_cui_seeded_layout":true}]
    }}}});
    let doc = a.doc.clone();
    for (old, new) in [
        ("page_3", "page_4"),
        ("auto:3", "auto:4"),
        ("seeded:3", "seeded:4"),
        ("auto:2", "auto:2"),
        ("catalog_3_straight_01", "catalog_3_straight_01"),
    ] {
        let mut e = Editor::new(&a, 0)?;
        e.data["layout"]["layout_id"] = json!(old);
        e.restructure(Change::CopyPanel)?;
        assert_eq!(e.data["layout"]["layout_id"], new);
        e.apply(&mut a)?;
        let mut edited = Editor::new(&a, 0)?;
        assert_eq!(edited.data["layout"]["layout_id"], new);
        assert_eq!(edited.data["layout"]["seed"], 9007199254740993_u64);
        edited.restructure(Change::DeletePanel)?;
        assert_eq!(edited.data["layout"]["layout_id"], old);
        a.history(false);
        assert_eq!(a.doc, doc);
    }
    a.catalog = V::Null;
    let mut e = Editor::new(&a, 0)?;
    e.restructure(Change::CopyPanel)?;
    assert_eq!(e.data["layout"]["layout_id"], "page_3");
    Ok(())
}
