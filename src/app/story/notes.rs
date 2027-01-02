//! 兼容节点没有页格附注的执行协议。仅在用户核对四类字段并明确选择目录版式后
//! 生成新标签。撤销栈保留整份原稿，不把备份放入可能交给后端的工作流元数据。
use super::*;
use serde::de::{Deserializer, MapAccess, Visitor};

const PAGE: [&str; 2] = ["page_no", "page_summary"];
const PANEL: [&str; 2] = ["title", "note"];

pub(super) fn present(data: &V) -> bool {
    PAGE.iter().any(|k| data.get(*k).is_some())
        || list(&data["panels"])
            .iter()
            .any(|p| PANEL.iter().any(|k| p.get(*k).is_some()))
}

/// serde_json 默认对重复键取最后一份。预览不能展示一份、删除多份，因此拒绝
/// 待修改对象中所有重复键，包括使用不同 Unicode 转义表示的同一个字段名。
struct Members;
impl<'de> Visitor<'de> for Members {
    type Value = Vec<(String, &'de RawValue)>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("分镜对象")
    }
    fn visit_map<M: MapAccess<'de>>(
        self,
        mut map: M,
    ) -> std::result::Result<Self::Value, M::Error> {
        let mut names = HashSet::new();
        let mut members = vec![];
        while let Some((key, value)) = map.next_entry::<String, &'de RawValue>()? {
            if !names.insert(key.clone()) {
                return Err(serde::de::Error::custom("分镜含重名字段"));
            }
            members.push((key, value));
        }
        Ok(members)
    }
}

fn fields(raw: &str) -> Result<Vec<(String, &RawValue)>> {
    serde_json::Deserializer::from_str(raw)
        .deserialize_map(Members)
        .map_err(|_| anyhow::anyhow!("分镜含重名字段或对象格式无效，请先核对原文"))
}

/// 只移除明确列出的键值和对应逗号。用解析器返回的值边界定位整项，保留未触及
/// 的键写法、台词转义、数字精度、空白和扩展字段，不按字符串中的逗号分段。
fn omit(raw: &str, names: &[&str]) -> Result<String> {
    let mut out = String::from("{");
    let mut at = 1;
    for (key, value) in fields(raw)? {
        let end = value.get().as_ptr() as usize - raw.as_ptr() as usize + value.get().len();
        if !names.contains(&key.as_str()) {
            let part = raw.get(at..end).context("分镜字段范围无效")?;
            if out.len() == 1 && at != 1 {
                out.push_str(part.trim_start().strip_prefix(',').context("缺少分隔符")?);
            } else {
                out.push_str(part);
            }
        }
        at = end;
    }
    out.push_str(&raw[at..]);
    Ok(out)
}

fn body(raw: &str, data: &V, layout: &V) -> Result<String> {
    let root: &RawValue = serde_json::from_str(raw)?;
    let page = omit(root.get(), &PAGE)?;
    let tokens: BTreeMap<String, &RawValue> = serde_json::from_str(&page)?;
    let panels: Vec<&RawValue> = serde_json::from_str(tokens["panels"].get())?;
    let mut edits = vec![];
    for part in panels {
        edits.push((part, omit(part.get(), &PANEL)?));
    }
    let layout_tokens: BTreeMap<_, _> = fields(tokens["layout"].get())?.into_iter().collect();
    edits.push((layout_tokens["layout_id"], layout["layout_id"].to_string()));
    let result = splice(raw, vec![(root, splice(&page, edits)?)])?;
    let mut expected = data.clone();
    for name in PAGE {
        expected.as_object_mut().unwrap().shift_remove(name);
    }
    for panel in expected["panels"].as_array_mut().unwrap() {
        for name in PANEL {
            panel.as_object_mut().unwrap().shift_remove(name);
        }
    }
    expected["layout"]["layout_id"] = layout["layout_id"].clone();
    ensure!(
        result.len() <= MAX && serde_json::from_str::<V>(&result)? == expected,
        "附注副本回读不一致或超长，未更改文档"
    );
    Ok(result)
}

pub(super) fn begin(e: &Editor, a: &App) -> Result<V> {
    let n = &e.original;
    ensure!(
        a.tabs.id() == e.tab
            && e.scope.is_none()
            && a.sub.is_none()
            && !a.working()
            && a.doc["nodes"][e.idx] == *n
            && present(&e.data),
        "原分镜已变化或正在执行，请重新打开"
    );
    ensure!(
        local(n)
            && n["mode"].as_i64().unwrap_or(0) == 0
            && list(&n["inputs"]).iter().all(|p| p["link"].is_null())
            && n["widgets_values"][1] == "",
        "请先核对接线、工作模式和外层版式覆盖"
    );
    let class = crate::multiline::JSON_PAGE;
    let meta = &a.catalog[class];
    ensure!(
        meta["category"] == "Better-CUI/compat"
            && meta["input"]["required"]["layout_override"][1]["better_cui_layouts"].is_array(),
        "请先加载含版式目录的 Better-CUI 分镜兼容节点声明"
    );
    ensure!(
        crate::saved_widgets::conflict(n, meta).is_none()
            && n.get("widgets_values_named")
                .is_none_or(|copy| crate::multiline::PAGE_FIELDS
                    .iter()
                    .enumerate()
                    .all(|(i, (k, _))| copy.get(*k) == Some(&n["widgets_values"][i]))),
        "分镜位置值与具名值不一致，请先核对原文"
    );
    ensure!(
        !e.dirty(),
        "请先应用分镜修改。也可返回后重开，在副本预览里单独选版"
    );
    ensure!(
        e.data
            .get("page_no")
            .is_none_or(|v| v.is_i64() || v.is_u64())
            && e.data.get("page_summary").is_none_or(V::is_string)
            && list(&e.data["panels"])
                .iter()
                .all(|p| PANEL.iter().all(|k| p.get(*k).is_none_or(V::is_string))),
        "附注字段类型未知，请在原文中核对"
    );
    let layout = e.data["layout"].clone();
    body(&e.base, &e.data, &layout)?;
    Ok(layout)
}

pub(super) fn show(e: &mut Editor, ui: &mut Ui) -> Option<Action> {
    let layout = e.review_layout.as_mut()?;
    let panels = list(&e.data["panels"]);
    let mut action = None;
    egui::CentralPanel::default().show(ui, |ui| {
        ui.heading("核对分镜执行副本");
        ui.label(
            "尚未核实附注如何影响画面。仅从副本的当前分镜删除下列字段，其他节点和缓存原样保留。",
        );
        ui.weak("原标签和原文保留。新标签可用 Ctrl+Z 撤销，创建不会保存或提交。");
        ui.separator();
        e.palette
            .show(ui, layout, panels.len(), e.selected, &e.numbers[0]);
        let ready = e.palette.fixed(layout, panels.len());
        if ready {
            ui.label(format!("副本版式 · {}", text(&layout["layout_id"])));
        } else {
            ui.colored_label(
                C::LIGHT_YELLOW,
                "请明确选择匹配的目录版式。历史报告可能已过期。",
            );
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("返回分镜").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                action = Some(Action::Back);
            }
            if ui
                .add_enabled(ready, Button::new("移除所列附注并创建新标签"))
                .clicked()
            {
                action = Some(Action::CreateReviewed);
            }
        });
        if !e.error.is_empty() {
            ui.colored_label(C::LIGHT_RED, &e.error);
        }
        ui.separator();
        let count = |k: &str| panels.iter().filter(|p| p.get(k).is_some()).count();
        ui.strong(format!(
            "page_no × {}   page_summary × {}   title × {}   note × {}",
            usize::from(e.data.get("page_no").is_some()),
            usize::from(e.data.get("page_summary").is_some()),
            count("title"),
            count("note")
        ));
        egui::ScrollArea::vertical()
            .id_salt(("review", e.id))
            .show(ui, |ui| {
                let mut row = |label: String, value: &V| {
                    ui.strong(label);
                    ui.add(
                        egui::Label::new(
                            value
                                .as_str()
                                .map_or_else(|| value.to_string(), str::to_owned),
                        )
                        .wrap()
                        .selectable(true),
                    );
                };
                for name in PAGE {
                    if let Some(value) = e.data.get(name) {
                        row(name.into(), value);
                    }
                }
                for (i, panel) in panels.iter().enumerate() {
                    for name in PANEL {
                        if let Some(value) = panel.get(name) {
                            row(format!("第 {} 格 · {name}", i + 1), value);
                        }
                    }
                }
            });
    });
    action
}

pub(super) fn create(e: &Editor, a: &mut App) -> Result<()> {
    begin(e, a)?;
    let layout = e.review_layout.as_ref().context("请先核对附注")?;
    let count = e.order.len();
    let fresh = layouts::Palette::read(&a.catalog, &a.doc, &e.original);
    ensure!(
        e.palette.unchanged(&fresh, layout, count),
        "请重新核对目录版式"
    );
    let raw = body(&e.base, &e.data, layout)?;
    let mut doc = a.doc.clone();
    let node = &mut doc["nodes"][e.idx];
    node["widgets_values"][0] = json!(raw);
    if node["widgets_values_named"].is_object() {
        node["widgets_values_named"]["json_text"] = json!(raw);
    }
    let id = key(&node["id"]);
    let api = prompt::compile(&doc, &a.catalog).context("执行副本未通过整图编译")?;
    ensure!(
        api[&id]["class_type"] == crate::multiline::JSON_PAGE
            && api[&id]["inputs"]["json_text"] == raw,
        "分镜正文未能原样进入执行图，请先检查下游输出"
    );
    let original = a.doc.clone();
    a.add_document(doc, None);
    a.undo.push(original);
    a.saved = V::Null;
    a.dirty = Some(true);
    a.status = "已创建分镜执行副本，Ctrl+Z 可还原原稿。尚未提交。".into();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::click;
    use super::*;

    #[test]
    fn exact_annotation_removal_retains_escaped_text_and_custom_fields() -> Result<()> {
        let raw = r#"  {"page_no": 3, "layout":{"layout_id":"auto:1","cfg":4.500,"seed":18446744073709551615},"panels":[{"title":"{,}","note":"hi", "scene_en":"a,b\u4E00","plugin":[1e2,null]}],"page_summary":"memo"}  "#;
        let data: V = serde_json::from_str(raw)?;
        let result = body(raw, &data, &json!({"layout_id":"catalog_1"}))?;
        assert!(result.contains(r#""cfg":4.500,"seed":18446744073709551615"#));
        assert!(result.contains(r#""scene_en":"a,b\u4E00","plugin":[1e2,null]"#));
        assert!(!present(&serde_json::from_str(&result)?));
        for duplicate in [
            raw.replace(r#""title":"#, r#""\u0074itle":"dup","title":"#),
            raw.replace(r#""page_no":"#, r#""page_no":4,"page_no":"#),
        ] {
            assert!(body(&duplicate, &data, &data["layout"]).is_err());
        }
        Ok(())
    }

    #[test]
    fn review_blocks_unselected_or_changed_layout_and_source() -> Result<()> {
        let mut app = App::new(
            parse(include_str!("../../../examples/storyboard.json"))?,
            None,
            String::new(),
        );
        let node = &mut app.doc["nodes"][0];
        let mut data: V = serde_json::from_str(text(&node["widgets_values"][0]))?;
        data["page_summary"] = json!("保留原文");
        data["layout"]["layout_id"] = json!("auto:3");
        let raw = data.to_string();
        node["widgets_values"][0] = json!(raw);
        node["widgets_values_named"]["json_text"] = json!(raw);
        let doc = app.doc.clone();
        let page = json!({"id":"test_3","name":"三格","width":1024,"height":1536,
            "panels":[[[0.,0.],[1.,0.],[1.,0.3]],[[0.,0.35],[1.,0.35],[1.,0.65]],[[0.,0.7],[1.,0.7],[1.,1.]]]});
        app.catalog = json!({"MossJSONPage":{"category":"Better-CUI/compat","input":{"required":{
            "json_text":["STRING",{}],"layout_override":["STRING",{"better_cui_layouts":[page]}],"seed_override":["INT",{}]}}}});
        let mut e = Editor::new(&app, 0)?;
        e.review_layout = Some(begin(&e, &app)?);
        assert!(
            create(&e, &mut app)
                .unwrap_err()
                .to_string()
                .contains("目录版式")
        );
        e.review_layout.as_mut().unwrap()["layout_id"] = json!("test_3");
        let catalog = app.catalog.clone();
        app.catalog["MossJSONPage"]["input"]["required"]["layout_override"][1]["better_cui_layouts"]
            [0]["panels"][0][0][0] = json!(0.1);
        assert!(
            create(&e, &mut app)
                .unwrap_err()
                .to_string()
                .contains("目录版式")
        );
        app.catalog = catalog;
        app.doc["nodes"][0]["widgets_values"][2] = json!(11);
        assert!(
            create(&e, &mut app)
                .unwrap_err()
                .to_string()
                .contains("原分镜")
        );
        app.doc["nodes"][0]["widgets_values"][2] = json!(-1);
        e.data["page_summary"] = json!("尚有草稿");
        assert!(begin(&e, &app).is_err());
        assert!(app.doc == doc && app.tab_count() == 1 && app.undo.is_empty());
        Ok(())
    }

    /// 跨进程只传目标节点的输入和对应报告，不把文档写到磁盘，屏蔽子进程所有输出。
    fn probe(before: &V, after: &V, report: &str) -> Result<bool> {
        use std::process::{Command, Stdio};
        let Some(python) = std::env::var_os("BETTER_CUI_STORY_REVIEW_PYTHON") else {
            return Ok(false);
        };
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("scripts/compat/story_review_probe.py");
        let mut child = Command::new(python)
            .args(["-B", "-s", "-X", "utf8"])
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let write = serde_json::to_writer(
            child.stdin.take().unwrap(),
            &json!({"before":before,"after":after,"report":report}),
        );
        let status = child.wait()?;
        ensure!(
            write.is_ok() && status.success(),
            "本机分镜执行结果未匹配报告"
        );
        Ok(true)
    }

    #[test]
    #[ignore = "需本机分镜 PNG 子目录与含兼容版式的完整节点目录"]
    fn historical_reviewed_notes() -> Result<()> {
        let cat = crate::compat::read_catalog(std::path::Path::new(
            &std::env::var_os("BETTER_CUI_STORY_CATALOG").context("缺少目录")?,
        ))?;
        let mut dirs = vec![PathBuf::from(
            std::env::var_os("BETTER_CUI_PNG_HISTORY").context("缺少 PNG 目录")?,
        )];
        let (mut reviewed, mut direct, mut verified) = (0, 0, 0);
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir)? {
                let entry = entry?;
                let ty = entry.file_type()?;
                if ty.is_dir() {
                    dirs.push(entry.path());
                    continue;
                }
                if !ty.is_file()
                    || entry
                        .path()
                        .extension()
                        .is_none_or(|e| !e.eq_ignore_ascii_case("png"))
                {
                    continue;
                }
                let Ok(source) = load(&entry.path()) else {
                    continue;
                };
                for (idx, n) in list(&source["nodes"])
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| local(n))
                {
                    let data: V = serde_json::from_str(text(&n["widgets_values"][0]))?;
                    if !present(&data) {
                        continue;
                    }
                    let link = list(&source["links"])
                        .iter()
                        .find(|l| slot(l, 1) == &n["id"] && slot(l, 2) == 6)
                        .context("缺少报告")?;
                    let target = list(&source["nodes"])
                        .iter()
                        .position(|dst| &dst["id"] == slot(link, 3))
                        .context("缺少展示")?;
                    let mut doc = source.clone();
                    let display = &mut doc["nodes"][target];
                    // 仅在内存中模拟用户已核对并选中画布文字，不更改历史文件。
                    if let Some(fixed) = crate::app::show_cache::resolved(display, true) {
                        *display = fixed;
                    } else {
                        direct += 1;
                    }
                    let report = crate::extensions::single_display(display)
                        .context("展示不唯一")?
                        .to_owned();
                    let mut app = App::new(doc.clone(), None, String::new());
                    app.use_snapshot(cat.clone())?;
                    app.inspect_node(&key(&n["id"]))?;
                    app.open_story()?;
                    let ctx = egui::Context::default();
                    for label in [
                        "预览附注副本",
                        "采用上次报告版式",
                        "返回分镜",
                        "预览附注副本",
                    ] {
                        click(&ctx, &mut app, label, 0.);
                    }
                    ensure!(
                        app.doc == doc && app.undo.is_empty() && app.tab_count() == 1,
                        "取消影响原稿"
                    );
                    click(&ctx, &mut app, "采用上次报告版式", 0.);
                    click(&ctx, &mut app, "移除所列附注并创建新标签", 0.);
                    ensure!(
                        app.story.is_none()
                            && app.tab_count() == 2
                            && app.undo.len() == 1
                            && app.path.is_none()
                            && app.serial == 0,
                        "未能创建可撤销的独立副本"
                    );
                    let api =
                        prompt::export_graph(&app.doc, &app.catalog).context("副本导出失败")?;
                    let inputs = &api[key(&n["id"])]["inputs"];
                    let changed = &app.doc["nodes"][idx];
                    ensure!(
                        inputs == &changed["widgets_values_named"]
                            && inputs["json_text"] == changed["widgets_values"][0],
                        "执行图与画布值不一致"
                    );
                    let edited: V = serde_json::from_str(text(&inputs["json_text"]))?;
                    ensure!(!present(&edited), "仍有附注");
                    verified += usize::from(probe(&n["widgets_values_named"], inputs, &report)?);
                    let copy = app.doc.clone();
                    app.history(false);
                    ensure!(app.doc == doc, "撤销未恢复原稿");
                    app.history(true);
                    ensure!(app.doc == copy, "重做未恢复副本");
                    app.activate(0)?;
                    ensure!(app.doc == doc && app.undo.is_empty(), "原标签发生变化");
                    reviewed += 1;
                }
            }
        }
        ensure!(reviewed > 0, "未命中附注分镜");
        println!(
            "story_review reviewed={reviewed} direct={direct} checked={verified} exported={reviewed} undo={reviewed} submitted=0 written=0"
        );
        Ok(())
    }
}
