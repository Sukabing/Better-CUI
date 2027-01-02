//! 选图结果只允许写入打开窗口时的实例。在异步返回期间如果切页、
//! 载入新文件、替换节点或修改其参数，整次草稿失效。
use super::*;
use crate::board::{
    self, conversion,
    picker::{Outcome, Picker},
};

/// 运行前临时汇总每个不兼容图库的用户选择。全部确认后才提交首个任务，
/// 中途取消会连同已确认节点的临时候选一起释放。
struct Preparation {
    batch: jobs::Batch,
    indices: Vec<usize>,
}

pub(super) enum OfflineChoice {
    Draw,
    Convert,
}

pub(super) struct BoardDialog {
    run: Option<Preparation>,
    pub(super) picker: Picker,
    tab: u64,
    sub: Option<usize>,
    idx: usize,
    original: V,
    base: String,
}

impl App {
    /// 固定测试入口不能接受用户文件、搜索词或服务器地址。
    pub(crate) fn board_sample(
        ctx: &egui::Context,
        convert: bool,
        targets: Option<&[String]>,
    ) -> Result<Self> {
        let base = "http://127.0.0.1:18189";
        let catalog = backend::catalog(base)?;
        ensure!(
            catalog[board::CLASS]["python_module"] == "custom_nodes.better_board_fixture",
            "需要本机合成图库"
        );
        let mut app = Self::new(
            parse(include_str!("../../examples/board.json"))?,
            None,
            base.into(),
        );
        app.event(ctx, Event::Catalog(catalog));
        app.inspect_node("1")?;
        if let Some(targets) = targets {
            let n = &mut app.edit()["nodes"][0];
            conversion::sample(n);
            n["widgets_values"][1] = json!(1);
            n["widgets_values"][3] = json!("increment");
            prompt::sync_named(n, &V::Null);
            app.repeats = 2;
            ensure!(app.offer_board_run(false, targets)?, "未打开临时抽取");
            ensure!(
                app.serial == 0
                    && app
                        .board_dialog
                        .as_ref()
                        .and_then(|d| d.run.as_ref())
                        .is_some_and(|r| r.batch.targets == targets),
                "测试目标已变化"
            );
        } else if convert {
            conversion::sample(&mut app.edit()["nodes"][0]);
            app.open_board_conversion(0)?;
        } else {
            app.open_board(0, 0);
        }
        app.board_dialog.as_mut().unwrap().picker.fixture(ctx)?;
        app.board_probe = Some(0);
        Ok(app)
    }

    /// 启用和停用只改变专用属性，不删除插件字段。用户可以撤销并切回原后端。
    pub(super) fn toggle_board_draw(&mut self, idx: usize) -> Result<()> {
        let next = board::draw::toggle(self.g(), idx, &self.catalog[board::CLASS])?;
        self.widget = None;
        self.checkpoint();
        self.status = if board::draw::requested(&next) {
            "已启用列表抽取 · 先检查候选和数量，再手动运行"
        } else {
            "已关闭列表抽取 · 保留候选列表和随机参数"
        }
        .into();
        self.edit()["nodes"][idx] = next;
        Ok(())
    }

    pub(super) fn open_board_conversion(&mut self, idx: usize) -> Result<()> {
        self.require_server()?;
        ensure!(self.sub.is_none(), "只支持根画布的图库转换");
        let plan = conversion::plan(&self.doc, idx, &self.catalog[board::CLASS])?;
        self.open_board(idx, conversion::SELECTION);
        self.board_dialog.as_mut().unwrap().picker.conversion = Some(plan);
        Ok(())
    }

    /// 普通列表编辑不会变更端口。只有从转换入口打开的草稿允许替换节点布局。
    fn commit_board_conversion(&mut self, d: &BoardDialog, replace: Option<bool>) -> Result<()> {
        ensure!(d.picker.conversion.is_some(), "缺少转换确认");
        let mut raw = d.original["widgets_values"][conversion::SELECTION].clone();
        if let Some(replace) = replace {
            d.picker.apply(&mut raw, replace)?;
        }
        let mut next = conversion::fixed(&self.doc, d.idx, &self.catalog[board::CLASS], &raw)?;
        // 转换前的筛选位于第六个控件，固定版只有三个控件。在候选节点
        // 上应用筛选改动，与选图、端口变更一起提交到同一个撤销点。
        if d.picker.write_filter(&mut next["widgets_values"][1])? {
            prompt::sync_named(&mut next, &self.catalog[board::CLASS]);
        }
        self.install_fixed_board(d.idx, next);
        Ok(())
    }

    /// 在线选图和离线沿用原列表都已在副本上验证过端口，只记一次撤销。
    fn install_fixed_board(&mut self, idx: usize, next: V) {
        self.widget = None;
        self.checkpoint();
        self.edit()["nodes"][idx] = next;
        crate::switches::after_edit(&mut self.doc, self.sub);
        self.schedule_triggers(idx);
        self.status = "已转为固定版图库 · Ctrl+Z 可撤销".into();
    }

    /// 离线目录没有可用的搜索接口。只有用户点击时才返回编辑动作，
    /// 调用方需要结束本帧的旧属性编辑，避免覆盖已经转换的新控件。
    pub(super) fn offline_board_controls(&self, ui: &mut Ui, idx: usize) -> Option<OfflineChoice> {
        ui.colored_label(C::LIGHT_YELLOW, "离线目录仅支持固定列表。");
        if self.sub.is_some() {
            ui.weak("子图中的随机选图需要匹配的插件。");
            return None;
        }
        let meta = &self.catalog[board::CLASS];
        let plan = match conversion::plan(&self.doc, idx, meta) {
            Ok(plan) => plan,
            Err(e) => {
                ui.weak(e.to_string());
                return None;
            }
        };
        ui.weak("可编辑本地候选或连接匹配的后端。搜索图片和临时抽取需要联网。");
        if ui.button("启用列表抽取").clicked() {
            return Some(OfflineChoice::Draw);
        }
        if plan.saved == 0 {
            ui.weak("尚无已选条目，添加后可转为固定版。");
            return None;
        }
        let mut confirm = false;
        ui.push_id((self.tabs.id(), idx, "fixed_gallery"), |ui| {
            ui.menu_button("用已有列表转为固定版…", |ui| {
                ui.set_max_width(225.);
                ui.label(format!(
                    "保留 {} 条选图和筛选条件，移除随机控件、种子和搜索设置。可撤销。",
                    plan.saved
                ));
                if ui.button("确认转换").clicked() {
                    confirm = true;
                    ui.close();
                }
                if ui.button("取消").clicked() {
                    ui.close();
                }
            });
        });
        confirm.then_some(OfflineChoice::Convert)
    }

    /// 确认时重新校验原列表和接线，转换仅修改内存中的文档。
    pub(super) fn apply_offline_board(&mut self, idx: usize, action: OfflineChoice) -> Result<()> {
        match action {
            OfflineChoice::Draw => self.toggle_board_draw(idx),
            OfflineChoice::Convert => {
                ensure!(self.sub.is_none(), "只支持根画布的图库转换");
                let raw = &self.doc["nodes"][idx]["widgets_values"][conversion::SELECTION];
                let next = conversion::fixed(&self.doc, idx, &self.catalog[board::CLASS], raw)?;
                self.install_fixed_board(idx, next);
                Ok(())
            }
        }
    }

    pub(super) fn open_board(&mut self, idx: usize, slot: usize) {
        if self.block_offline() {
            return;
        }
        let mut picker = Picker::new(&self.base, slot, &self.g()["nodes"][idx]);
        picker.page_draw = slot == conversion::SELECTION
            && self.sub.is_none()
            && conversion::plan(&self.doc, idx, &self.catalog[board::CLASS]).is_ok();
        self.board_dialog = Some(BoardDialog {
            picker,
            run: None,
            tab: self.tabs.id(),
            sub: self.sub,
            idx,
            original: self.g()["nodes"][idx].clone(),
            base: self.base.clone(),
        });
    }

    /// 整页替换和启用列表抽取共享一个撤销点。先在副本检查后端、连线、种子
    /// 和去重后的候选数量，任一条件不满足都保留原节点和当前搜索页。
    fn commit_board_page(&mut self, d: &BoardDialog) -> Result<String> {
        self.require_server()?;
        ensure!(self.sub.is_none(), "只支持根画布的图库抽取");
        let meta = &self.catalog[board::CLASS];
        let mut node = if board::draw::requested(&d.original) {
            conversion::plan(&self.doc, d.idx, meta)?;
            d.original.clone()
        } else {
            board::draw::toggle(&self.doc, d.idx, meta)?
        };
        let count = d
            .picker
            .apply_page(&mut node["widgets_values"][conversion::SELECTION])?;
        prompt::sync_named(&mut node, meta);
        board::draw::resolve(&node, &self.doc["links"], meta, true)?;
        let fields = board::names(&node).context("图库布局已变化")?;
        self.apply_widgets(d.idx, node, &fields)?;
        Ok(format!("已启用列表抽取 · 候选 {count} 张 · Ctrl+Z 可撤销"))
    }

    /// 整图沿用原来的根画布次序。部分运行由分支编译器按真实上游给出名单，
    /// 未选分支上的失效图库不能拦住当前输出，也不能额外要求用户搜索。
    pub(super) fn offer_board_run(&mut self, front: bool, targets: &[String]) -> Result<bool> {
        let meta = &self.catalog[board::CLASS];
        let mut candidates = list(&self.doc["nodes"])
            .iter()
            .enumerate()
            .filter(|(_, n)| board::mismatch(n, meta) && !board::draw::requested(n))
            .peekable();
        if candidates.peek().is_none() {
            return Ok(false);
        }
        let indices = if targets.is_empty() {
            let switches = crate::switches::Plan::read(&self.doc)?;
            let mut indices = Vec::new();
            for (idx, n) in candidates {
                if matches!(switches.reported(None, idx, n), 2 | 4) {
                    continue;
                }
                if conversion::plan(&self.doc, idx, meta).is_err() {
                    return Ok(false);
                }
                indices.push(idx);
            }
            indices
        } else {
            // 如果实际依赖中有其他错误，留给严格提交路径刷新目录并提供节点定位。
            let Ok(plan) =
                prompt::plan_outputs(&self.doc, &self.catalog, targets, self.sub.is_none())
            else {
                return Ok(false);
            };
            plan.pages
        };
        if indices.is_empty() {
            return Ok(false);
        }
        self.require_server()?;
        ensure!(self.sub.is_none(), "请返回根画布核对临时图库候选");
        let batch = jobs::Batch {
            doc: self.doc.clone(),
            remaining: self.repeats - 1,
            front,
            targets: targets.to_vec(),
            pages: vec![],
        };
        self.next_board_run(Preparation { batch, indices })?;
        Ok(true)
    }

    fn next_board_run(&mut self, prep: Preparation) -> Result<()> {
        let step = prep.batch.pages.len();
        let Some(&idx) = prep.indices.get(step) else {
            ensure!(
                !self.busy && self.runs.len() + prep.batch.remaining < jobs::LIMIT,
                "队列已满，请稍后再试"
            );
            self.submit_batch(prep.batch, true);
            return Ok(());
        };
        self.require_server()?;
        self.open_board(idx, conversion::SELECTION);
        let mut dialog = self.board_dialog.take().context("无法打开图库")?;
        dialog.picker.for_run(
            (&dialog.original, &self.doc["links"]),
            prep.batch.remaining + 1,
            prep.batch.front,
            step + 1,
            prep.indices.len(),
            &prep.batch.targets,
        )?;
        // 不能把多图库、选定输出或批次请求变成一次完整执行。只提供核对入口，
        // 不会在用户取消抽取、搜索失败或站点无响应时自动使用旧文本。
        dialog.picker.prompt_copy = prep.indices.len() == 1
            && prep.batch.remaining == 0
            && prep.batch.targets.is_empty()
            && recovery::has_saved_prompt(&self.doc, idx, &self.catalog);
        dialog.run = Some(prep);
        self.status = "等待核对临时图库候选，尚未提交".into();
        self.board_dialog = Some(dialog);
        Ok(())
    }

    /// 不经 apply_widgets 或撤销栈。先在私有副本上同步本批查询与实际候选，
    /// 包含当前页面已排好序的提示词，再按固定版端口和数量规则验证。
    fn stage_board_page(&self, d: &BoardDialog) -> Result<board::draw::Page> {
        self.require_server()?;
        let meta = &self.catalog[board::CLASS];
        ensure!(
            d.run.is_some() && !board::draw::requested(&d.original),
            "缺少临时抽取确认"
        );
        let mut node = board::draw::toggle(&self.doc, d.idx, meta)?;
        d.picker.save_query(&mut node)?;
        d.picker
            .apply_page(&mut node["widgets_values"][conversion::SELECTION])?;
        prompt::sync_named(&mut node, meta);
        board::draw::Page::capture(d.idx, &node, &self.doc["links"], meta)
    }

    pub(super) fn board_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.board_dialog.take() else {
            return;
        };
        if self.tabs.id() != d.tab
            || self.sub != d.sub
            || self.base != d.base
            || self.g()["nodes"][d.idx] != d.original
            || d.run.as_ref().is_some_and(|p| {
                p.batch.doc != self.doc
                    || self.reconnect.is_some()
                    || conversion::plan(&self.doc, d.idx, &self.catalog[board::CLASS]).is_err()
            })
        {
            self.status = "图库目标已变化，未写入草稿".into();
            return;
        }
        match d.picker.show(ctx) {
            Outcome::Pending => self.board_dialog = Some(d),
            Outcome::Cancel => {
                if d.run.is_some() {
                    self.status = "已取消图库抽取，未提交".into();
                }
            }
            Outcome::ReviewPrompt => {
                if let Some(prep) = d.run
                    && d.picker.prompt_copy
                {
                    self.review_copy(prep.batch.front);
                }
            }
            Outcome::RunPage => match self.stage_board_page(&d) {
                Ok(page) => {
                    let mut prep = d.run.take().expect("已验证运行草稿");
                    prep.batch.pages.push(page);
                    if let Err(e) = self.next_board_run(prep) {
                        self.status = e.to_string();
                    }
                }
                Err(e) => {
                    d.picker.failed_write(&e);
                    self.board_dialog = Some(d);
                }
            },
            Outcome::UseSaved => {
                if let Err(e) = self.commit_board_conversion(&d, None) {
                    self.status = e.to_string();
                }
            }
            Outcome::Apply(replace) if d.picker.conversion.is_some() => {
                if let Err(e) = self.commit_board_conversion(&d, Some(replace)) {
                    self.status = e.to_string();
                }
            }
            outcome @ (Outcome::Apply(_)
            | Outcome::SaveFilter
            | Outcome::SaveQuery
            | Outcome::DrawPage) => {
                let mut n = d.original.clone();
                let Some(fields) = board::names(&n) else {
                    return;
                };
                let change = (|| -> Result<String> {
                    if matches!(outcome, Outcome::DrawPage) {
                        return self.commit_board_page(&d);
                    }
                    if matches!(outcome, Outcome::SaveQuery) {
                        ensure!(d.picker.save_query(&mut n)?, "搜索条件未变化");
                        self.apply_widgets(d.idx, n, &fields)?;
                        return Ok("已保存搜索条件 · Ctrl+Z 可撤销".into());
                    }
                    let values = &mut n["widgets_values"];
                    let filtered = d.picker.write_filter(&mut values[d.picker.slot + 1])?;
                    let count = if let Outcome::Apply(replace) = outcome {
                        d.picker.apply(&mut values[d.picker.slot], replace)?
                    } else {
                        0
                    };
                    if !filtered && count == 0 {
                        return Ok("所选图片已在列表中".into());
                    }
                    self.apply_widgets(d.idx, n, &fields)?;
                    Ok(if count > 0 {
                        format!("已写入 {count} 张图片 · Ctrl+Z 可撤销")
                    } else {
                        "已保存图库筛选 · Ctrl+Z 可撤销".into()
                    })
                })();
                match change {
                    Ok(msg) => self.status = msg,
                    Err(e) => {
                        d.picker.failed_write(&e);
                        self.board_dialog = Some(d);
                    }
                }
            }
        }
    }
}

/// 仅由 scripts/compat/board_live.py 创建的回环夹具触发。检查直接抽取从真实
/// 按钮到后端回执的完整路径，不能把缓存的 ShowText 或旧列表当作搜索结果。
#[cfg(test)]
#[test]
#[ignore = "需要独立 18221 合成图库"]
fn board_draw_direct_live() -> Result<()> {
    use super::tests::{gesture, text_control, tick};
    let module = std::env::var("BETTER_CUI_BOARD_LIVE")?;
    ensure!(
        module.starts_with("better_board_draw_"),
        "需要专用的图库测试服务"
    );
    let base = "http://127.0.0.1:18221";
    let cat = backend::catalog(base)?;
    ensure!(
        cat[board::CLASS]["python_module"] == format!("custom_nodes.{module}"),
        "不是本次启动的合成图库"
    );
    for prompts_only in [true, false] {
        let ctx = egui::Context::default();
        let mut doc = parse(include_str!("../../examples/board-branches.json"))?;
        if prompts_only {
            // 只有 prompts 端口接预览。删去其他分支，避免空白图冒充图库结果。
            doc["nodes"] = json!([doc["nodes"][0], doc["nodes"][2]]);
            doc["nodes"][0]["outputs"][0]["links"] = V::Null;
            doc["links"] = json!([doc["links"][1]]);
        }
        let mut app = App::new(doc, None, base.into());
        app.event(&ctx, Event::Catalog(cat.clone()));
        app.repeats = 2;
        let original = app.doc.clone();
        app.start(true);
        for _ in 0..4 {
            tick(&ctx, &mut app, vec![]);
        }
        assert_eq!(app.serial, 0);
        assert!(app.board_dialog.is_some(), "{}", app.status);
        let pos = text_control(&ctx, &mut app, "按条件抽取并运行", 0.);
        gesture(&ctx, &mut app, pos, pos);
        let start = std::time::Instant::now();
        while app.board_dialog.is_some() {
            ensure!(start.elapsed() < Duration::from_secs(20), "自动抽取未完成");
            std::thread::sleep(Duration::from_millis(10));
            tick(&ctx, &mut app, vec![]);
        }
        let mut texts = Vec::new();
        let mut colors = Vec::new();
        let mut queued = Vec::new();
        while app.working() {
            let event = app.rx.recv_timeout(Duration::from_secs(25))?;
            if let Event::Run(seq, ev) = &event {
                match ev.as_ref() {
                    Event::Queued(task) => queued.push(task.clone()),
                    Event::Text(id, t) if id == "3" => texts.push((*seq, t.clone())),
                    Event::Output(id, img, _, _) if id == "2" => {
                        colors.push((*seq, img.pixels()[0]))
                    }
                    _ => {}
                }
            }
            app.event(&ctx, event);
        }
        texts.sort_by_key(|(seq, _)| *seq);
        colors.sort_by_key(|(seq, _)| *seq);
        assert_eq!(queued.len(), 2, "{}", app.status);
        // 用后端保留的每轮快照和直连 PreviewAny 回执复核，不能误读当前已推进的种子 44。
        for (task, seed, position) in [(&queued[0], 42, 2), (&queued[1], 43, 1)] {
            let history = backend::get(&backend::http(), &format!("{base}/history/{task}"))?;
            let summary = crate::board::draw::receipt::summarize(&history, task)?;
            assert!(summary.contains(&format!("种子 {seed} · 2 选 1 · 顺序 {position}")));
            assert!(summary.contains("与执行图选中项一致") && summary.contains("与重算文字一致"));
        }
        assert_eq!(texts.len(), 2);
        assert_eq!(texts[0].1, r"test series, tree \(leaf\)");
        assert_eq!(texts[1].1, "test series, blue sky");
        if prompts_only {
            assert!(colors.is_empty());
        } else {
            assert_eq!(colors.len(), 2);
            assert_eq!(colors[0].1, C::from_rgb(75, 150, 100));
            assert_eq!(colors[1].1, C::from_rgb(80, 141, 204));
        }
        let mut expected = original;
        expected["nodes"][0]["widgets_values"][2] = json!(44);
        prompt::sync_named(&mut expected["nodes"][0], &cat[board::CLASS]);
        assert_eq!(app.doc, expected);
        println!(
            "board_direct prompt_only={prompts_only} tasks=2 seed=42,43 next=44 text=match draw_receipts=2"
        );
    }
    Ok(())
}
