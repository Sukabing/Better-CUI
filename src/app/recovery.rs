//! 在隔离副本上尝试已知、可解释的恢复方案。严格编译仍走原有入口，
//! 不替用户选择模型、执行工作流、伪造节点声明或改动已打开的原件。
use super::timeline_recovery::{self, Choice};
use super::*;
use crate::{board, h3, loop_video, multiline, saved_widgets};

const CATEGORY: &str = "Better-CUI/compat";

pub(crate) struct CopyPlan {
    pub(crate) doc: V,
    changes: Vec<String>,
    prompt: Option<String>,
}

pub(super) struct Dialog {
    tab: u64,
    source: V,
    plan: Result<CopyPlan>,
}

/// 旧图库没有候选图片。仅当唯一的 ShowText 直接接在 prompts 上，且图像
/// 输出没有使用者时，才允许显式冻结它的上一次显示值。它可能早已过期。
fn saved_prompt(doc: &V, gallery: &V) -> Result<String> {
    let values = &gallery["widgets_values"];
    ensure!(
        values[1] == 1 && list(&gallery["inputs"]).iter().all(|p| p["link"].is_null()),
        "仅支持没有旁路输入且一次抽取一项的图库"
    );
    let mut saved = None;
    for edge in list(&doc["links"])
        .iter()
        .filter(|edge| slot(edge, 1) == &gallery["id"])
    {
        ensure!(
            port(edge, 2)? == 1,
            "图片输出已接线，不能仅用历史提示词替代"
        );
        let dest = list(&doc["nodes"])
            .iter()
            .find(|n| &n["id"] == slot(edge, 3))
            .context("下游节点不存在")?;
        if dest["type"] != "ShowText|pysssss" {
            continue;
        }
        let input = &dest["inputs"][port(edge, 4)?];
        let body = text(&dest["widgets_values"][0]);
        ensure!(
            saved.is_none()
                && input["name"] == "text"
                && input["type"] == "STRING"
                && &input["link"] == slot(edge, 0)
                && list(&dest["widgets_values"]).len() == 1
                && dest["widgets_values_named"]
                    .get("text_0")
                    .is_none_or(|v| v == body)
                && !body.trim().is_empty()
                && body.len() <= 65536,
            "显示文本为空、存在多个候选或具名值不一致，请手动选图"
        );
        saved = Some(body.to_owned());
    }
    saved.context("没有直接相连的上次显示文本，请使用图库选择器")
}

/// 不按节点编号猜接线。只处理两个独立文本框加一个空开关的特定草稿。
/// 按画布从上到下映射，保留开关原值，并预览 STRING 而非 show_help。
fn text_draft(doc: &mut V, catalog: &V) -> Result<String> {
    let nodes = list(&doc["nodes"]);
    ensure!(
        nodes.len() == 3 && list(&doc["links"]).is_empty() && subgraphs(doc).is_empty(),
        "请改用「为多个端口接上预览」自行选择"
    );
    let mut sources = Vec::new();
    let mut switch = None;
    for (i, n) in nodes.iter().enumerate() {
        ensure!(
            !matches!(n["mode"].as_i64(), Some(2 | 4))
                && n["outputs"][0]["type"] == "STRING"
                && n["outputs"][0]["name"] == "STRING",
            "文本端口或工作模式不匹配"
        );
        match text(&n["type"]) {
            "PrimitiveStringMultiline" => sources.push(i),
            "CR Text Input Switch" => switch = Some(i),
            _ => anyhow::bail!("未知的草稿结构，请手动选择预览端口"),
        }
    }
    let target = switch.context("草稿缺少文本开关")?;
    ensure!(sources.len() == 2, "需要两个文本框");
    let y = |i: usize| pair(&nodes[i]["pos"])[1];
    if y(sources[0]) > y(sources[1]) {
        sources.swap(0, 1);
    }
    ensure!(
        y(sources[0]) < y(sources[1]),
        "两个文本框高度相同，无法判断上下顺序"
    );
    let inputs = list(&nodes[target]["inputs"]);
    let mut links = vec![];
    for (i, name) in ["text1", "text2"].iter().enumerate() {
        let slot = inputs
            .iter()
            .position(|p| p["name"] == *name && p["type"] == "STRING" && p["link"].is_null())
            .context("开关缺少空闲的文本输入")?;
        links.push(((sources[i], 0), (target, slot)));
    }
    let note = format!(
        "文本 #{}、#{} 按从上到下接至开关 #{} 的 text1、text2。新增 PreviewAny 显示当前选项，空文本需自行填写。",
        key(&nodes[sources[0]]["id"]),
        key(&nodes[sources[1]]["id"]),
        key(&nodes[target]["id"])
    );
    for (source, dest) in links {
        connect(doc, source, dest)?;
    }
    partial::append_preview(doc, catalog, target, 0)?;
    Ok(note)
}

/// 只接受已安装的四种兼容节点。用户原有的同名节点不应被套用本包的路径
/// 或文件清理策略。后端的声明和运行条件由用户连接或导入的快照提供。
pub(crate) fn prepare(source: &V, catalog: &V) -> Result<CopyPlan> {
    ensure!(catalog.is_object(), "请先读取节点目录");
    // 老版本序列化时会留下已不存在的输出引用。只能从完整边表恢复；
    // 如果目标输入、源端口或 ID 也有冲突，repair_outputs 会拒绝副本。
    let (normalized, repairs) = repair_outputs(source)?;
    let source = &normalized;
    let mut doc = source.clone();
    let mut changes = vec![];
    let mut prompt = None;
    let switches = crate::switches::Plan::read(source)?;
    for (idx, n) in list(&source["nodes"]).iter().enumerate() {
        let class = text(&n["type"]);
        if !prompt::included(class, catalog, switches.reported(None, idx, n)) {
            continue;
        }
        let meta = &catalog[class];
        if matches!(
            class,
            h3::MANIFEST | loop_video::TIMELINE | saved_widgets::MUX | multiline::JSON_PAGE
        ) {
            ensure!(
                meta.is_object(),
                "后端缺少 {class}。可安装 integrations/better_cui_compat 后重新连接，或使用匹配的原插件。"
            );
        }
        let bridge = meta["category"] == CATEGORY;
        match class {
            board::CLASS if board::mismatch(n, meta) && !board::draw::requested(n) => {
                let plan = board::conversion::plan(source, idx, meta)?;
                ensure!(
                    plan.saved == 0 && prompt.is_none(),
                    "请通过图库选择器核对已有候选或多个图库"
                );
                let body = saved_prompt(source, n)?;
                let raw = json!({"selections":[{"prompt":body}]}).to_string();
                doc["nodes"][idx] = board::conversion::fixed(source, idx, meta, &V::String(raw))?;
                changes.push(
                    concat!(
                        "使用 ShowText 上次显示的文字作为固定提示词。此文本可能已过期。",
                        "副本不再随机选图，也不访问外部图库。"
                    )
                    .into(),
                );
                prompt = Some(body);
            }
            loop_video::TIMELINE if loop_video::invalid(n) => {
                ensure!(
                    list(&n["inputs"])
                        .iter()
                        .any(|p| p["name"] == "fps" && !p["link"].is_null()),
                    "帧率没有接线，请先在属性里确认实际帧率"
                );
                let (repaired, backup) =
                    timeline_recovery::repaired(&doc, catalog, idx, Choice::Current)?;
                doc = repaired;
                changes
                    .push("沿用帧率接线和现稿。无效备用帧率改为 24，无效种子策略改为固定。".into());
                if backup.is_some() {
                    changes.push("另一稿保留在便签中，分享时也会包含。".into());
                }
            }
            h3::MANIFEST if bridge => {
                let keys = saved_widgets::saved_order(n).context("未识别的合并清单布局")?;
                let index = keys
                    .iter()
                    .position(|k| k == "delete_sources")
                    .context("缺少清理开关")?;
                ensure!(
                    saved_widgets::conflict(n, meta).is_none()
                        && list(&n["inputs"])
                            .iter()
                            .all(|p| p["name"] != "delete_sources" || p["link"].is_null()),
                    "删除选项已接线或清单字段不一致"
                );
                let next = &mut doc["nodes"][idx];
                next["widgets_values"][index] = json!(false);
                prompt::sync_named(next, meta);
                changes.push(
                    concat!(
                        "H3 兼容节点保留源片段。运行前核对后端输出目录和有序分段清单。",
                        "导演台请选择分段导出并完整运行。已有片段可用「文件 → 按顺序拼接视频…」。"
                    )
                    .into(),
                );
            }
            multiline::JSON_PAGE if bridge => {
                changes.push(
                    "分镜改用 Better-CUI 模板。核对提示词、参数和尺寸，可能与原插件不同。".into(),
                );
            }
            saved_widgets::MUX if bridge => {
                changes.push(
                    "后端 FFmpeg 混流需要输入目录里的原片、匹配的音轨长度和标准 MMAudio 模型。"
                        .into(),
                );
            }
            _ => {}
        }
    }
    if changes.is_empty() {
        match prompt::compile(source, catalog) {
            Err(err) if err.is::<prompt::NoOutput>() => {
                changes.push(text_draft(&mut doc, catalog)?)
            }
            Err(err) => return Err(err),
            // 编译的是已重建索引的副本。即使没有其他改动，也要让用户能取回它。
            Ok(_) if repairs != 0 => {}
            Ok(_) => anyhow::bail!("原图已能编译，无需创建兼容副本"),
        }
    }
    if repairs > 0 {
        changes.push(format!(
            "按边表重建 {repairs} 个输出端口的连线索引，保留原始连线。"
        ));
    }
    crate::switches::after_edit(&mut doc, None);
    verify_links(&doc)?;
    prompt::compile(&doc, catalog).context("兼容副本仍未通过编译")?;
    Ok(CopyPlan {
        doc,
        changes,
        prompt,
    })
}

impl App {
    pub(crate) fn offer_recovery(&mut self) {
        self.recovery = Some(Dialog {
            tab: self.tabs.id(),
            source: self.doc.clone(),
            plan: prepare(&self.doc, &self.catalog),
        });
    }

    pub(super) fn recovery_window(&mut self, ctx: &egui::Context) {
        let Some(d) = self.recovery.take() else {
            return;
        };
        if d.tab != self.tabs.id() || d.source != self.doc {
            self.status = "原图已变化，请重新检查兼容副本".into();
            return;
        }
        let mut create = false;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("compat-copy")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 54.).clamp(285., 550.));
            ui.heading("创建兼容副本");
            ui.weak("保留原标签。不会排队或写入磁盘。");
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 215.).clamp(90., 410.))
                .show(ui, |ui| match &d.plan {
                    Ok(copy) => {
                        for msg in &copy.changes {
                            ui.add_space(5.);
                            ui.label(msg);
                        }
                        if let Some(body) = &copy.prompt {
                            ui.add_space(8.);
                            ui.group(|ui| {
                                ui.add(egui::Label::new(body).wrap().selectable(true));
                            });
                        }
                        ui.add_space(10.);
                        ui.colored_label(
                            C::LIGHT_YELLOW,
                            "副本已通过本地编译。实际运行还需核对素材、模型与插件。",
                        );
                    }
                    Err(e) => {
                        ui.label(format!("{e:#}"));
                    }
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if d.plan.is_ok() {
                    create = ui
                        .add_enabled(!self.working(), Button::new("在新标签创建副本"))
                        .clicked();
                }
                close = ui.button("关闭").clicked();
            });
        });
        if create && let Ok(copy) = d.plan {
            self.add_document(copy.doc, None);
            self.saved = V::Null;
            self.dirty = Some(true);
            self.status = "已创建兼容副本，请核对后另存或运行".into();
        } else if !close && !modal.should_close() {
            self.recovery = Some(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{gesture, text_control, tick};

    fn sample() -> Result<(V, V)> {
        Ok((
            parse(include_str!("../../examples/compat-text.json"))?,
            serde_json::from_str(include_str!(
                "../../scripts/compat/compat-text-catalog.json"
            ))?,
        ))
    }

    #[test]
    fn compatibility_text_recovery_preserves_switch_order_and_source() -> Result<()> {
        let (mut source, cat) = sample()?;
        source["nodes"].as_array_mut().unwrap().swap(0, 1);
        let copy = prepare(&source, &cat)?;
        let api = prompt::compile(&copy.doc, &cat)?;
        assert_eq!(api["3"]["inputs"]["Input"], 2);
        assert_eq!(api["3"]["inputs"]["text1"], json!(["1", 0]));
        assert_eq!(api["3"]["inputs"]["text2"], json!(["2", 0]));
        assert_eq!(api["4"]["inputs"]["source"], json!(["3", 0]));
        assert!(list(&source["links"]).is_empty());
        assert!(prepare(&copy.doc, &cat).is_err());
        source["nodes"][0]["pos"][1] = source["nodes"][1]["pos"][1].clone();
        assert!(prepare(&source, &cat).is_err());
        Ok(())
    }

    #[test]
    fn compatibility_repairs_only_cross_checked_output_indices() -> Result<()> {
        let (mut source, cat) = sample()?;
        source["nodes"][0]["outputs"][0]["links"] = json!([77, 78]);
        let plan = prepare(&source, &cat)?;
        assert_eq!(plan.changes.len(), 2);
        assert_eq!(source["nodes"][0]["outputs"][0]["links"], json!([77, 78]));
        verify_links(&plan.doc)?;
        source["nodes"][2]["inputs"][0]["link"] = json!(77);
        assert!(prepare(&source, &cat).is_err());
        Ok(())
    }

    #[test]
    fn compatibility_keeps_index_only_repairs() -> Result<()> {
        let (source, cat) = sample()?;
        let valid = prepare(&source, &cat)?.doc;
        let mut stale = valid.clone();
        stale["nodes"][0]["outputs"][0]["links"] = json!([98, 99]);
        let plan = prepare(&stale, &cat)?;
        assert_eq!(plan.changes.len(), 1);
        assert_eq!(plan.doc, valid);
        assert_eq!(stale["nodes"][0]["outputs"][0]["links"], json!([98, 99]));
        Ok(())
    }

    #[test]
    fn compatibility_text_copy_ui_cancel_then_open() -> Result<()> {
        let (source, cat) = sample()?;
        let mut app = App::new(source.clone(), None, String::new());
        app.use_snapshot(cat)?;
        let ctx = egui::Context::default();
        for action in ["关闭", "在新标签创建副本"] {
            app.offer_recovery();
            for _ in 0..4 {
                tick(&ctx, &mut app, vec![]);
            }
            let pos = text_control(&ctx, &mut app, action, 320.);
            gesture(&ctx, &mut app, pos, pos);
            assert!(app.recovery.is_none());
            if action == "关闭" {
                assert_eq!(app.tab_count(), 1);
                assert_eq!(app.doc, source);
            }
        }
        assert_eq!(app.tab_count(), 2);
        assert!(app.path.is_none() && app.serial == 0);
        prompt::compile(&app.doc, &app.catalog)?;
        app.activate(0)?;
        assert_eq!(app.doc, source);
        assert!(app.undo.is_empty());
        Ok(())
    }

    #[test]
    fn compatibility_gallery_requires_unique_direct_text() -> Result<()> {
        let mut doc = parse(include_str!("../../examples/board-branches.json"))?;
        let mut cat: V = serde_json::from_str(include_str!(
            "../../scripts/compat/board-branch-catalog.json"
        ))?;
        let mut gallery = doc["nodes"][0].clone();
        gallery["outputs"][0]["links"] = V::Null;
        gallery["outputs"][1]["links"] = json!([1]);
        doc["nodes"] = json!([gallery,{"id":2,"type":"ShowText|pysssss","pos":[500,0],"size":[250,100],
            "inputs":[{"name":"text","type":"STRING","link":1}],"outputs":[],
            "widgets_values":["line one\nline two"],"widgets_values_named":{"text_0":"line one\nline two"}}]);
        doc["links"] = json!([[1, 1, 1, 2, 0, "STRING"]]);
        cat["ShowText|pysssss"] = json!({"output_node":true,"input":{"required":{"text":["STRING",{"forceInput":true}]}},"output":[]});
        let original = doc.clone();
        let plan = prepare(&doc, &cat)?;
        let api = prompt::compile(&plan.doc, &cat)?;
        let data: V = serde_json::from_str(text(&api["1"]["inputs"]["selection_data"]))?;
        assert_eq!(
            data,
            json!({"selections":[{"prompt":"line one\nline two"}]})
        );
        assert_eq!(original, doc);
        doc["nodes"][1]["widgets_values_named"]["text_0"] = json!("stale");
        assert!(prepare(&doc, &cat).is_err());
        doc["nodes"][1]["widgets_values_named"] = V::Null;
        doc["nodes"][0]["widgets_values"][1] = json!(2);
        assert!(prepare(&doc, &cat).is_err());
        Ok(())
    }
}
