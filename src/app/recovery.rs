//! 在隔离副本上尝试已知、可解释的恢复方案。严格编译仍走原有入口，
//! 只有用户核对方案后明确选择运行，才允许从新标签提交一次。原标签不参与种子推进。
use super::timeline_recovery::{self, Choice};
use super::*;
use crate::{board, h3, loop_video, multiline, saved_widgets};

mod text_draft;

const CATEGORY: &str = "Better-CUI/compat";

#[derive(PartialEq)]
pub(crate) struct CopyPlan {
    api: V,
    // 相同 class_type 和参数也可能来自不同插件。只绑定实际执行的类，
    // 避免模型列表或无关节点的刷新导致误报。
    modules: BTreeMap<String, String>,
    outputs: Vec<String>,
    blocked: Option<String>,
    pub(crate) doc: V,
    changes: Vec<String>,
    prompt: Option<String>,
    draft: Option<text_draft::Draft>,
}

pub(super) struct Dialog {
    tab: u64,
    source: V,
    plan: Result<CopyPlan>,
    front: bool,
    // 每次打开都隔离输入框撤销记录，避免取消后重新打开仍能撤销到上次文字。
    session: egui::Id,
}

/// 预览和排队之间后端可能重启或切换插件。重新用原图推导方案，同时核对新
/// 标签实际编译的执行图，避免用过时的确认提交一份有不同副作用的任务。
pub(super) struct Approval {
    source: V,
    plan: CopyPlan,
}

impl Approval {
    pub(super) fn verify(&self, doc: &V, api: &V, catalog: &V) -> Result<()> {
        ensure!(
            doc == &self.plan.doc
                && api == &self.plan.api
                && prepare_with(&self.source, catalog, self.plan.draft.as_ref())? == self.plan,
            "副本或后端节点声明发生变化，请核对后重新运行"
        );
        Ok(())
    }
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
        let body = crate::extensions::single_display(dest)
            .context("显示文本为空、存在多个候选或具名值不一致，请手动选图")?;
        ensure!(
            saved.is_none()
                && input["name"] == "text"
                && input["type"] == "STRING"
                && &input["link"] == slot(edge, 0)
                && body.len() <= 65536,
            "显示文本为空、存在多个候选或具名值不一致，请手动选图"
        );
        saved = Some(body.to_owned());
    }
    saved.context("没有直接相连的上次显示文本，请使用图库选择器")
}

/// 图库弹窗只预判文字是否可用。实际方案仍须在点击核对后通过整图编译。
pub(super) fn has_saved_prompt(doc: &V, idx: usize, catalog: &V) -> bool {
    board::conversion::plan(doc, idx, &catalog[board::CLASS]).is_ok_and(|plan| plan.saved == 0)
        && saved_prompt(doc, &doc["nodes"][idx]).is_ok()
}

/// 只接受已安装的四种兼容节点。用户原有的同名节点不应被套用本包的路径
/// 或文件清理策略。后端的声明和运行条件由用户连接或导入的快照提供。
pub(crate) fn prepare(source: &V, catalog: &V) -> Result<CopyPlan> {
    prepare_with(source, catalog, None)
}

/// 再次核验时从原件和用户明确选择的接线、文本重新构造，避免重新套用默认顺序。
fn prepare_with(
    source: &V,
    catalog: &V,
    requested: Option<&text_draft::Draft>,
) -> Result<CopyPlan> {
    ensure!(catalog.is_object(), "请先读取节点目录");
    // 老版本序列化时会留下已不存在的输出引用。只能从完整边表恢复；
    // 如果目标输入、源端口或 ID 也有冲突，repair_outputs 会拒绝副本。
    let original = source;
    let (normalized, repairs) = repair_outputs(source)?;
    let source = &normalized;
    let mut doc = source.clone();
    let mut changes = vec![];
    let mut prompt = None;
    let mut draft = None;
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
            Err(err)
                if err.is::<prompt::NoOutput>() || text_draft::missing_switch(source, catalog) =>
            {
                let (note, form) =
                    text_draft::connect_copy(original, &mut doc, catalog, requested)?;
                changes.push(note);
                draft = Some(form);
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
    let api = prompt::compile(&doc, catalog).context("兼容副本仍未通过编译")?;
    let mut modules = BTreeMap::new();
    let mut outputs = Vec::new();
    for (id, node) in api.as_object().context("无效执行图")? {
        let class = text(&node["class_type"]);
        let meta = &catalog[class];
        modules.insert(class.to_owned(), text(&meta["python_module"]).to_owned());
        if meta["output_node"] == true {
            outputs.push(format!("#{id} {class}"));
        }
    }
    // 清单等提交限制不妨碍离线创建或继续编辑副本。
    let blocked = segments::before_submit(&api, catalog)
        .err()
        .map(|e| format!("{e:#}"));
    Ok(CopyPlan {
        api,
        modules,
        outputs,
        blocked,
        doc,
        changes,
        prompt,
        draft,
    })
}

impl App {
    pub(crate) fn offer_recovery(&mut self) {
        self.review_copy(false);
    }

    pub(crate) fn check_recovery_preview(&self) -> Result<()> {
        let dialog = self.recovery.as_ref().context("没有兼容副本预览")?;
        ensure!(dialog.plan.is_ok(), "无法生成有效兼容方案，跳过测量");
        Ok(())
    }

    pub(super) fn review_copy(&mut self, front: bool) {
        self.recovery = Some(Dialog {
            tab: self.tabs.id(),
            source: self.doc.clone(),
            plan: prepare(&self.doc, &self.catalog),
            front,
            session: egui::Id::unique(("draft-session", uuid::Uuid::new_v4())),
        });
    }

    /// 目录请求返回前用户可能已经切换标签、改变批次或打开了别的编辑器。
    /// 只接收仍归属于当前根图的那一次请求，忽略过时的建议。
    pub(super) fn receive_recovery(&mut self, seq: u64, tab: u64, plan: CopyPlan) {
        let Some(batch) = &self.submitting else {
            return;
        };
        if self.tabs.id() != tab
            || self.serial != seq
            || self.sub.is_some()
            || batch.doc != self.doc
            || self.repeats != 1
            || batch.remaining != 0
            || !batch.pages.is_empty()
            || !batch.targets.is_empty()
            || self.board_dialog.is_some()
            || self.upgrade_rules.is_some()
            || self.preview_choices.is_some()
            || self.recovery.is_some()
            || self.mask.is_some()
            || self.director.is_some()
            || self.story.is_some()
            || self.boxes.is_some()
            || self.video_editor.is_some()
            || self.server_edit.is_some()
            || self.gallery.opened
            || self.jobs.viewer.is_some()
            || self.timing.is_some()
            || self.mux.is_some()
            || self.segments.is_some()
            || self.api_dialog.is_some()
            || self.widget.is_some()
            || self.inline.is_some()
            || self.search.is_some()
        {
            return;
        }
        self.recovery = Some(Dialog {
            tab,
            source: self.doc.clone(),
            plan: Ok(plan),
            front: batch.front,
            session: egui::Id::unique(("draft-session", uuid::Uuid::new_v4())),
        });
    }

    pub(super) fn recovery_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.recovery.take() else {
            return;
        };
        if d.tab != self.tabs.id() || d.source != self.doc {
            self.status = "原图已变化，请重新检查兼容副本".into();
            return;
        }
        let mut create = false;
        let mut run = false;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("compat-copy")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 54.).clamp(285., 550.));
            ui.heading("创建兼容副本");
            ui.weak("保留原标签，副本不会自动保存。");
            if d.plan.is_ok() {
                if self.reconnect.is_some() {
                    ui.weak("当前使用离线目录。连接后端后可运行副本。");
                } else if d.front {
                    ui.weak("选择运行时将把副本插到队首，仅提交一次。");
                } else {
                    ui.weak("仅在选择运行时向当前后端提交一次完整副本。");
                }
            }
            ui.separator();
            let mut edited = false;
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 215.).clamp(90., 410.))
                .show(ui, |ui| match &mut d.plan {
                    Ok(copy) => {
                        if !copy.outputs.is_empty() {
                            ui.label(format!("整图输出 · {}", copy.outputs.join("、")));
                        }
                        for msg in &copy.changes {
                            ui.add_space(5.);
                            ui.label(msg);
                        }
                        if let Some(form) = &mut copy.draft {
                            edited = form.edit(ui, d.session);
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
                            copy.blocked.as_deref().unwrap_or(
                                "副本已通过本地编译。实际运行还需核对素材、模型与插件。",
                            ),
                        );
                    }
                    Err(e) => {
                        ui.label(format!("{e:#}"));
                    }
                });
            if edited && let Ok(copy) = &d.plan {
                // 提交按钮只能作用于刚看到的接线和正文。
                d.plan = prepare_with(&d.source, &self.catalog, copy.draft.as_ref());
            }
            ui.separator();
            if self.reconnect.is_none() && d.plan.as_ref().is_ok_and(|p| p.draft.is_some()) {
                ui.weak("运行一次会把两个文本框的内容发送到当前后端。");
            }
            ui.horizontal_wrapped(|ui| {
                if let Ok(copy) = &d.plan {
                    create = ui
                        .add_enabled(!self.working(), Button::new("在新标签创建副本"))
                        .clicked();
                    if self.reconnect.is_none() && copy.blocked.is_none() {
                        run = ui
                            .add_enabled(!self.working(), Button::new("在新标签运行一次"))
                            .clicked();
                    }
                }
                close = ui.button("关闭").clicked();
            });
        });
        if (create || run)
            && let Ok(copy) = d.plan
        {
            self.add_document(copy.doc.clone(), None);
            self.saved = V::Null;
            self.dirty = Some(true);
            self.status = "已创建兼容副本，请核对后另存或运行".into();
            if run {
                // 新标签始终是单次整图。原标签的重复次数、输出选择和撤销记录均不继承。
                let batch = jobs::Batch {
                    doc: self.doc.clone(),
                    remaining: 0,
                    front: d.front,
                    targets: vec![],
                    pages: vec![],
                };
                self.submit_checked(
                    batch,
                    true,
                    Some(Approval {
                        source: d.source,
                        plan: copy,
                    }),
                );
            }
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
    fn compatibility_text_draft_edits_preview_and_cancel() -> Result<()> {
        use crate::app::output_tests::click;
        let (mut source, cat) = sample()?;
        // 与空白草稿一样保留位置值和具名副本。这里的输入是测试事件产生的合成文字。
        for n in &mut source["nodes"].as_array_mut().unwrap()[..2] {
            n["widgets_values"][0] = json!("");
            n["widgets_values_named"] = json!({"value":""});
        }
        source["nodes"][2]["widgets_values_named"] = json!({"Input":2});
        let mut app = App::new(source.clone(), None, String::new());
        app.catalog = cat;
        let ctx = egui::Context::default();
        app.offer_recovery();
        click(&ctx, &mut app, "填写文本 #2");
        tick(
            &ctx,
            &mut app,
            vec![egui::Event::Paste("合成文字\n第二行".into())],
        );
        text_control(&ctx, &mut app, "运行一次会把两个文本框", 395.);
        click(&ctx, &mut app, "互换接线");
        click(&ctx, &mut app, "输出 text1");
        text_control(&ctx, &mut app, "本地预览 #2 · 合成文字", 395.);
        let mut dialog = app.recovery.take().unwrap();
        let plan = dialog.plan?;
        assert_eq!(plan.api["3"]["inputs"]["text1"], json!(["2", 0]));
        assert_eq!(plan.api["3"]["inputs"]["text2"], json!(["1", 0]));
        assert_eq!(plan.api["3"]["inputs"]["Input"], 1);
        assert_eq!(plan.api["2"]["inputs"]["value"], "合成文字\n第二行");
        assert_eq!(
            plan.doc["nodes"][1]["widgets_values_named"]["value"],
            "合成文字\n第二行"
        );
        assert_eq!(plan.doc["nodes"][2]["widgets_values_named"]["Input"], 1);
        let mut approval = Approval {
            source: source.clone(),
            plan,
        };
        approval.verify(&approval.plan.doc, &approval.plan.api, &app.catalog)?;
        assert!(app.doc == source && app.serial == 0 && app.tab_count() == 1);
        // 两份值一起变化不会触发表单冲突。即使副本恰好已覆盖这段文字，也必须拒绝。
        approval.source["nodes"][1]["widgets_values"][0] = json!("原件有新内容");
        approval.source["nodes"][1]["widgets_values_named"]["value"] = json!("原件有新内容");
        assert!(
            approval
                .verify(&approval.plan.doc, &approval.plan.api, &app.catalog)
                .is_err()
        );
        // 取消后重新打开，选择和输入框均回到初始状态。
        dialog.plan = Ok(approval.plan);
        app.recovery = Some(dialog);
        click(&ctx, &mut app, "关闭");
        assert!(app.recovery.is_none() && app.doc == source);
        app.offer_recovery();
        let dialog = app.recovery.as_ref().unwrap();
        assert_eq!(
            dialog.plan.as_ref().unwrap().api["2"]["inputs"]["value"],
            ""
        );
        click(&ctx, &mut app, "互换接线");
        click(&ctx, &mut app, "在新标签创建副本");
        assert!(app.tab_count() == 2 && app.path.is_none() && app.serial == 0);
        let api = prompt::compile(&app.doc, &app.catalog)?;
        assert_eq!(api["3"]["inputs"]["text1"], json!(["2", 0]));
        app.activate(0)?;
        assert!(app.doc == source && app.undo.is_empty());
        Ok(())
    }

    #[test]
    fn compatibility_text_missing_switch_uses_native_branch_only_in_copy() -> Result<()> {
        use crate::app::output_tests::click;
        use crate::graph::branch;
        let (mut source, mut cat) = sample()?;
        source["nodes"][2]["widgets_values_named"] = json!({"Input":2});
        source["nodes"].as_array_mut().unwrap().swap(0, 1);
        cat[branch::CLASS] = branch::META.clone();
        let installed = cat.clone();
        cat.as_object_mut().unwrap().remove("CR Text Input Switch");
        assert!(prompt::compile(&source, &cat).is_err());
        let plan = prepare(&source, &cat)?;
        assert!(plan.changes[0].contains("BranchNode"));
        assert_eq!(plan.api["3"]["class_type"], branch::CLASS);
        assert_eq!(
            plan.api["3"]["inputs"],
            json!({
                "autogrow.branch0":["1",0],"autogrow.branch1":["2",0],
                "branch":"branch1","branch_names":{"__value__":["branch0","branch1"]}
            })
        );
        assert_eq!(plan.api["4"]["inputs"]["source"], json!(["3", 0]));
        let node = &plan.doc["nodes"][2];
        assert_eq!(node["pos"], source["nodes"][2]["pos"]);
        assert_eq!(node["inputs"][2]["name"], "autogrow.branch2");
        assert_eq!(node["inputs"][3]["name"], "branch");
        assert_eq!(node["widgets_values_named"]["branch"], "branch1");
        assert_eq!(node["properties"]["Node name for S&R"], branch::CLASS);
        let approval = Approval {
            source: source.clone(),
            plan,
        };
        let (doc, api) = (&approval.plan.doc, &approval.plan.api);
        approval.verify(doc, api, &cat)?;
        // 后端装回原插件后，旧确认必须失效，重新建副本恢复原开关。
        assert!(approval.verify(doc, api, &installed).is_err());
        assert_eq!(
            prepare(&source, &installed)?.api["3"]["class_type"],
            "CR Text Input Switch"
        );

        let mut app = App::new(source.clone(), None, String::new());
        app.use_snapshot(cat)?;
        let ctx = egui::Context::default();
        app.offer_recovery();
        click(&ctx, &mut app, "互换接线");
        click(&ctx, &mut app, "输出 text1");
        click(&ctx, &mut app, "在新标签创建副本");
        verify_links(&app.doc)?;
        let api = prompt::compile(&app.doc, &app.catalog)?;
        assert_eq!(api["3"]["inputs"]["branch"], "branch0");
        assert_eq!(api["3"]["inputs"]["autogrow.branch0"], json!(["2", 0]));
        assert_eq!(api["3"]["inputs"]["autogrow.branch1"], json!(["1", 0]));
        assert_eq!(app.serial, 0);
        app.activate(0)?;
        assert_eq!(app.doc, source);
        Ok(())
    }

    #[test]
    fn compatibility_text_native_branch_rejects_ambiguous_layouts() -> Result<()> {
        use crate::graph::branch;
        let (mut source, mut cat) = sample()?;
        cat.as_object_mut().unwrap().remove("CR Text Input Switch");
        assert!(prepare(&source, &cat).is_err());
        cat[branch::CLASS] = branch::META.clone();
        cat[branch::CLASS]["python_module"] = json!("custom_nodes.unknown");
        assert!(prepare(&source, &cat).is_err());
        cat[branch::CLASS] = branch::META.clone();
        cat[branch::CLASS]["input"]["required"]["branch_names"][1]["socketless"] = json!(false);
        assert!(prepare(&source, &cat).is_err());
        cat[branch::CLASS] = branch::META.clone();
        source["nodes"][2]["widgets_values_named"] = json!({"Input":1});
        assert!(prepare(&source, &cat).is_err());
        source["nodes"][2]["widgets_values_named"] = json!({"Input":2,"other":true});
        assert!(prepare(&source, &cat).is_err());
        source["nodes"][2]["widgets_values_named"] = V::Null;
        source["nodes"][2]["outputs"][1]["name"] = json!("another_output");
        assert!(prepare(&source, &cat).is_err());
        Ok(())
    }

    #[test]
    fn compatibility_text_draft_rejects_conflicting_fields() -> Result<()> {
        let (mut source, cat) = sample()?;
        source["nodes"][0]["widgets_values_named"] = json!({"value":"stale"});
        assert!(prepare(&source, &cat).is_err());
        source["nodes"][0]["widgets_values_named"] = V::Null;
        source["nodes"][2]["widgets_values"][0] = json!(3);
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
    fn approval_rechecks_source_and_actual_api() -> Result<()> {
        let (source, cat) = sample()?;
        let mut approval = Approval {
            plan: prepare(&source, &cat)?,
            source,
        };
        let doc = approval.plan.doc.clone();
        let api = approval.plan.api.clone();
        approval.verify(&doc, &api, &cat)?;
        let mut swapped = cat.clone();
        swapped["PreviewAny"]["python_module"] = json!("custom_nodes.other");
        assert!(approval.verify(&doc, &api, &swapped).is_err());
        let mut changed = api.clone();
        changed["3"]["inputs"]["Input"] = json!(1);
        assert!(approval.verify(&doc, &changed, &cat).is_err());
        assert!(approval.verify(&doc, &api, &json!({})).is_err());
        approval.source["nodes"][2]["widgets_values"][0] = json!(1);
        assert!(approval.verify(&doc, &api, &cat).is_err());
        Ok(())
    }

    #[test]
    fn stale_recovery_does_not_replace_active_work() -> Result<()> {
        let (source, cat) = sample()?;
        let mut app = App::new(source.clone(), None, String::new());
        app.submitting = Some(jobs::Batch {
            doc: source.clone(),
            remaining: 0,
            front: true,
            targets: vec![],
            pages: vec![],
        });
        let tab = app.tabs.id();
        let offer = || prepare(&source, &cat);
        app.receive_recovery(1, tab, offer()?);
        app.receive_recovery(0, tab + 1, offer()?);
        app.repeats = 2;
        app.receive_recovery(0, tab, offer()?);
        app.repeats = 1;
        app.doc["extra"] = json!({"edited":true});
        app.receive_recovery(0, tab, offer()?);
        assert!(app.recovery.is_none());
        app.doc = source.clone();
        app.receive_recovery(0, tab, offer()?);
        assert!(app.recovery.unwrap().front);
        assert!(app.runs.is_empty());
        Ok(())
    }

    /// 用户工作流只做本地回放。切换到新标签后重新编译，覆盖代理控件迁移、
    /// 清单提交前检查及副本与原图双向核对，不把文件名、正文或图送给后端。
    #[test]
    #[ignore = "需要本地工作流目录与 object_info 快照"]
    fn offline_copy_preflight() -> Result<()> {
        let folder = std::env::var("BETTER_CUI_COPY_DIR")?;
        let path = PathBuf::from(std::env::var("BETTER_CUI_COPY_CATALOG")?);
        let mut app = App::new(empty_workflow(), None, String::new());
        app.use_snapshot(crate::compat::read_catalog(&path)?)?;
        let mut total = 0;
        let mut direct = 0;
        let mut copies = 0;
        for entry in std::fs::read_dir(folder)? {
            let path = entry?.path();
            if !path.is_file()
                || path
                    .extension()
                    .is_none_or(|e| !e.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let source = load(&path)?;
            total += 1;
            let compiled = prompt::compile(&source, &app.catalog).is_ok();
            direct += usize::from(compiled);
            let Ok(plan) = prepare(&source, &app.catalog) else {
                ensure!(compiled, "存在无法创建副本且不能直接编译的工作流");
                continue;
            };
            app.add_document(plan.doc.clone(), None);
            let api = prompt::compile(&app.doc, &app.catalog)?;
            segments::before_submit(&api, &app.catalog)?;
            Approval { source, plan }.verify(&app.doc, &api, &app.catalog)?;
            copies += 1;
        }
        ensure!(copies > 0 && app.serial == 0 && app.reconnect.is_some());
        println!(
            "offline_copy_preflight total={total} direct={direct} copies={copies} submitted=0"
        );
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
        let mut app = App::new(doc.clone(), None, String::new());
        app.catalog = cat.clone();
        assert!(app.offer_board_run(true, &[])?);
        let ctx = egui::Context::default();
        assert!(app.board_dialog.as_ref().unwrap().picker.prompt_copy);
        // 图库比普通副本弹窗更宽，按钮可位于左侧画布区域。
        for _ in 0..4 {
            tick(&ctx, &mut app, vec![]);
        }
        let pos = text_control(&ctx, &mut app, "核对上次文字…", 0.);
        gesture(&ctx, &mut app, pos, pos);
        assert!(app.board_dialog.is_none());
        let preview = app.recovery.as_ref().unwrap();
        assert!(preview.front && preview.plan.as_ref().is_ok_and(|p| p == &plan));
        assert_eq!(app.doc, original);
        assert_eq!(app.serial, 0);
        // PNG 将一次输出保存为单元素数组。核对执行图而非画布字节，
        // 因为创建固定副本时还要保留 ShowText 原本的序列化格式。
        let mut embedded = doc.clone();
        embedded["nodes"][1]["widgets_values"][0] = json!(["line one\nline two"]);
        let cached = prepare(&embedded, &cat)?;
        assert_eq!(cached.api, plan.api);
        assert_eq!(cached.prompt, plan.prompt);
        assert_eq!(cached.doc["nodes"][1], embedded["nodes"][1]);
        embedded["nodes"][1]["widgets_values"][0] = json!(["first", "second"]);
        assert!(prepare(&embedded, &cat).is_err());
        doc["nodes"][1]["widgets_values_named"]["text_0"] = json!("stale");
        assert!(prepare(&doc, &cat).is_err());
        doc["nodes"][1]["widgets_values_named"] = V::Null;
        doc["nodes"][0]["widgets_values"][1] = json!(2);
        assert!(prepare(&doc, &cat).is_err());
        Ok(())
    }
}
