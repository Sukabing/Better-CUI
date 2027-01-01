//! 后端以实例链标识执行节点。同一份定义可同时被多个父节点引用，
//! 因而只按定义名或最后一段节点号搜索，会跳到错误的预览与参数。
use super::*;

/// 先完整验证再移动视口。排队后允许继续编辑，过期的路径不能把用户留在半路。
type Steps = Vec<(usize, usize)>;

/// 实例菜单和执行定位使用同一套 ID 校验。enter_last 为真时末段也是
/// 要进入的实例，为假时末段是留在当前图中选中的执行节点。
fn resolve_path(doc: &V, id: &str, enter_last: bool) -> Result<(Steps, usize)> {
    let mut parts = id.split(':').peekable();
    let mut steps = Vec::new();
    let mut scope = None;
    while let Some(part) = parts.next() {
        ensure!(!part.is_empty(), "执行路径缺少节点号");
        let mut nodes = list(&graph(doc, scope)["nodes"])
            .iter()
            .enumerate()
            .filter(|(_, n)| !n["id"].is_null() && key(&n["id"]) == part);
        let (index, node) = nodes.next().context("执行节点已不在当前工作流中")?;
        ensure!(nodes.next().is_none(), "执行路径中有重复节点号");
        if parts.peek().is_none() && !enter_last {
            return Ok((steps, index));
        }
        let mut defs = subgraphs(doc)
            .iter()
            .enumerate()
            .filter(|(_, d)| !d["id"].is_null() && d["id"] == node["type"]);
        let (child, _) = defs.next().context("执行路径中的子图已移除")?;
        ensure!(defs.next().is_none(), "执行路径中的子图定义不唯一");
        ensure!(
            steps.len() < 24 && !steps.iter().any(|&(_, d)| d == child),
            "子图嵌套过深或循环引用"
        );
        steps.push((index, child));
        if parts.peek().is_none() {
            return Ok((steps, index));
        }
        scope = Some(child);
    }
    anyhow::bail!("没有执行节点")
}

fn resolve(doc: &V, id: &str) -> Result<(Steps, usize)> {
    resolve_path(doc, id, false)
}

/// 诊断行不能只按定义中的数组下标校验。整条路径必须唯一，且仍然
/// 指向当时的定义和节点，否则不能定位或把该 ID 加入待提交目标。
pub(super) fn output_address(doc: &V, id: &str) -> Result<(Option<usize>, usize)> {
    let (steps, leaf) = resolve(doc, id)?;
    Ok((steps.last().map(|s| s.1), leaf))
}

impl App {
    /// 菜单可能在历史恢复前已经打开。沿路径重新查找节点和定义，不能使用旧数组下标。
    pub(super) fn enter_instance(
        &mut self,
        ctx: &egui::Context,
        path: &str,
        definition: &V,
    ) -> Result<()> {
        let (steps, _) = resolve_path(&self.doc, path, true)?;
        let sub = steps.last().context("缺少实例")?.1;
        ensure!(
            &subgraphs(&self.doc)[sub]["id"] == definition,
            "子图实例的定义已改变"
        );
        let prefix = format!("{path}:");
        self.follow_instance(ctx, &steps, &prefix)?;
        self.status = format!("当前实例 #{path} · 编辑子图会影响所有共享实例");
        Ok(())
    }

    /// 撤销可能移除实例而保留同一个共享定义。此时切回定义视图，
    /// 不能继续显示已删除实例的缓存预览，也不能误将它用作分支提交目标。
    pub(super) fn check_instance(&mut self) {
        let Some(sub) = self.sub else { return };
        let Some(path) = self
            .canvas
            .prefix
            .as_deref()
            .and_then(|p| p.strip_suffix(':'))
        else {
            return;
        };
        if !resolve_path(&self.doc, path, true)
            .is_ok_and(|(steps, _)| steps.last().is_some_and(|s| s.1 == sub))
        {
            self.parents.clear();
            self.canvas.prefix = None;
            self.status = "实例已变更 · 请从底栏重新选择子图实例".into();
        }
    }

    fn jump_running(&mut self, ctx: &egui::Context) -> Result<()> {
        self.focus_execution(ctx, &self.active.clone())
    }

    /// 运行中定位和分支列表使用相同的父级栈。检查分支时不改变正在执行的节点。
    pub(super) fn focus_execution(&mut self, ctx: &egui::Context, path: &str) -> Result<()> {
        let (steps, leaf) = resolve(&self.doc, path)?;
        self.follow_instance(ctx, &steps, path)?;
        self.focus_in_graph(leaf);
        Ok(())
    }

    /// 只退出分叉之后的层级，沿用手动打开实例的父图栈，Esc 可回到原视口。
    fn follow_instance(
        &mut self,
        ctx: &egui::Context,
        steps: &[(usize, usize)],
        path: &str,
    ) -> Result<()> {
        self.end_inline(ctx);
        self.ports = None;
        self.finder = None;
        if self.canvas.prefix.is_none() {
            self.navigate(None);
        }
        while self.sub.is_some() {
            let depth = self.parents.len();
            if depth > 0
                && depth <= steps.len()
                && self.sub == Some(steps[depth - 1].1)
                && self
                    .canvas
                    .prefix
                    .as_deref()
                    .is_some_and(|p| path.starts_with(p))
            {
                break;
            }
            self.back();
        }
        for &(node, _) in &steps[self.parents.len()..] {
            self.action(Action::Open(node))?;
        }
        Ok(())
    }

    /// 清除当前任务的两条进度。其他标签和排队中的任务均不受影响。
    pub(super) fn clear_progress(&mut self) {
        self.active.clear();
        self.progress = 0.;
        self.overall = None;
    }

    /// 分支运行只提交所选输出及上游。按任务区分，避免后续排队或其他标签改变当前口径。
    pub(super) fn progress_scope(&self) -> &'static str {
        if self.branches.contains_key(&self.visible) {
            "分支"
        } else {
            "全图"
        }
    }

    /// 执行节点可随时切换或暂时为空。进度独立显示，不覆盖步数与预计时间。
    pub(super) fn overall_bar(&self, ui: &mut Ui) {
        if let Some(count) = self.overall {
            let pct = count.percent();
            ui.add(
                egui::ProgressBar::new(count.done as f32 / count.total.max(1) as f32)
                    .desired_width(108.)
                    .text(format!("{} {pct}%", self.progress_scope())),
            )
            .on_hover_text(format!(
                "已报告完成或命中缓存的节点 {}/{}\n按本次提交的执行图计算。部分中间节点不回报完成事件。",
                count.done, count.total
            ));
        }
    }

    pub(super) fn execution_link(&mut self, ui: &mut Ui) {
        if ui
            .button("定位执行节点")
            .on_hover_text(format!("跳至 #{}", self.active))
            .clicked()
            && let Err(e) = self.jump_running(ui.ctx())
        {
            self.status = e.to_string();
        }
    }
}

/// 每个标签独立保留最近一次提交的诊断。较早任务在后台结束时不能覆盖
/// 用户刚看到的校验结果，诊断的归属也不能抢占另一个任务的实时预览。
#[derive(Default)]
pub(super) struct Problems {
    seq: u64,
    entries: Vec<crate::issues::Issue>,
}

fn issue_target(doc: &V, issue: &crate::issues::Issue) -> Result<(Steps, usize)> {
    ensure!(!issue.class.is_empty(), "后端未提供可验证的节点类型");
    let (steps, idx) = resolve(doc, &issue.path)?;
    let scope = steps.last().map(|s| s.1);
    ensure!(
        graph(doc, scope)["nodes"][idx]["type"] == issue.class,
        "节点类型已改变，请重新运行"
    );
    Ok((steps, idx))
}

impl Problems {
    /// 仅在画布布局重建时解析路径。直接标出当前层的实例，具体参数只在
    /// 对应叶节点标红。没有实例路径的定义视图不能借用某次执行的标记。
    pub(super) fn mark(&self, doc: &V, canvas: &Canvas, layout: &mut crate::canvas::Geometry) {
        let Some(prefix) = canvas.prefix.as_deref() else {
            return;
        };
        if self.entries.is_empty() {
            return;
        }
        let depth = prefix.matches(':').count();
        for issue in self.entries.iter().take(crate::issues::LIMIT) {
            if !issue.path.starts_with(prefix) {
                continue;
            }
            let Ok((steps, leaf)) = issue_target(doc, issue) else {
                continue;
            };
            if let Some(&(parent, _)) = steps.get(depth) {
                layout.failures.entry(parent).or_default();
            } else if depth == steps.len() {
                let inputs = layout.failures.entry(leaf).or_default();
                if !issue.input.is_empty() {
                    inputs.insert(issue.input.clone());
                }
            }
        }
    }
}

impl App {
    pub(super) fn begin_check(&mut self, seq: u64) {
        if !self.problems.entries.is_empty() {
            self.geometry = None;
        }
        self.problems = Problems {
            seq,
            ..Default::default()
        };
    }

    pub(super) fn receive_issues(&mut self, seq: u64, items: Vec<crate::issues::Issue>) {
        if seq != self.problems.seq {
            return;
        }
        // 部分校验失败后还可能遇到执行异常。让执行异常排在最前，保留已有输入提示。
        self.problems.entries.splice(0..0, items);
        self.problems.entries.truncate(crate::issues::LIMIT + 1);
        self.geometry = None;
    }

    fn jump_issue(&mut self, ctx: &egui::Context, index: usize) -> Result<()> {
        let issue = self
            .problems
            .entries
            .get(index)
            .context("诊断已过期")?
            .clone();
        self.focus_issue(ctx, &issue)
    }

    /// 分支预检不属于任何已提交的任务。复用错误定位，但不能覆盖上一次
    /// 提交的诊断列表，也不改动后台任务的状态和执行高亮。
    pub(super) fn focus_issue(
        &mut self,
        ctx: &egui::Context,
        issue: &crate::issues::Issue,
    ) -> Result<()> {
        let (steps, leaf) = issue_target(&self.doc, issue)?;
        let path = issue.path.clone();
        let message = format!("{} · #{} · {}", issue.stage, path, issue.message);
        self.follow_instance(ctx, &steps, &path)?;
        self.focus_in_graph(leaf);
        self.inspector = true;
        self.status = message;
        Ok(())
    }

    /// 后端不主动移动相机或切换标签。用户点选后重新验证完整路径，再沿用
    /// 执行定位的父级栈，让 Esc 能回到原来的缩放和位置。
    pub(super) fn problem_menu(&mut self, ui: &mut Ui) {
        use crate::issues::LIMIT;
        let count = self.problems.entries.len();
        if count == 0 {
            return;
        }
        let mut choice = None;
        let title = format!(
            "节点错误 {}{}",
            count.min(LIMIT),
            if count > LIMIT { "+" } else { "" }
        );
        let mut hits = [None; 3];
        let menu = ui.menu_button(RichText::new(title).color(C::LIGHT_RED), |ui| {
            ui.set_width((ui.ctx().content_rect().width() - 60.).clamp(220., 466.));
            ui.horizontal(|ui| {
                ui.strong("上次提交");
                ui.weak("点击定位节点");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("清除标记").clicked() {
                        choice = Some(None);
                    }
                });
            });
            self.branch_check_button(ui);
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(338.)
                .show(ui, |ui| {
                    for (i, v) in self.problems.entries.iter().take(LIMIT).enumerate() {
                        let input = if v.input.is_empty() {
                            String::new()
                        } else {
                            format!("  ·  {}", v.input)
                        };
                        let label = format!("{}  ·  #{}  {}{}", v.stage, v.path, v.class, input);
                        // 报错和受影响的输出分行显示。长行在当前菜单宽度内加省略号，
                        // 完整内容通过悬停读取，防止把半截输出 ID 误当作目标。
                        let mut lines = v.message.lines().filter(|s| !s.trim().is_empty());
                        let desc = lines.next().unwrap_or("未提供错误详情");
                        let detail = lines.next().unwrap_or_default();
                        let height = if detail.is_empty() { 48. } else { 68. };
                        let (rect, row) = ui.allocate_exact_size(
                            vec2(ui.available_width(), height),
                            egui::Sense::click(),
                        );
                        if i < 2 {
                            hits[i + 1] = Some(rect.center());
                        }
                        let p = ui.painter_at(rect);
                        p.rect_filled(
                            rect,
                            5.,
                            if row.hovered() {
                                ui.visuals().widgets.hovered.bg_fill
                            } else {
                                ui.visuals().faint_bg_color
                            },
                        );
                        let p = p.with_clip_rect(rect.shrink(4.));
                        for (dy, line, color) in [
                            (14., label.as_str(), C::LIGHT_RED),
                            (34., desc, C::from_gray(217)),
                            (54., detail, BLUE),
                        ] {
                            if line.is_empty() {
                                continue;
                            }
                            let mut job = egui::text::LayoutJob::simple_singleline(
                                line.into(),
                                egui::FontId::proportional(14.),
                                color,
                            );
                            job.wrap = egui::text::TextWrapping::truncate_at_width(
                                (rect.width() - 18.).max(1.),
                            );
                            let galley = p.layout_job(job);
                            let at = rect.min + vec2(9., dy - galley.size().y * 0.5);
                            p.galley(at, galley, color);
                        }
                        if row
                            .on_hover_text(format!("{label}\n{}", v.message))
                            .clicked()
                        {
                            choice = Some(Some(i));
                        }
                    }
                    if count > LIMIT {
                        ui.weak("仅显示前 96 项，请修正后重新运行");
                    }
                });
            if choice.is_some() {
                ui.close();
            }
        });
        hits[0] = Some(menu.response.rect.center());
        self.failure_hits(hits);
        match choice {
            Some(None) => self.begin_check(self.problems.seq),
            Some(Some(i)) => {
                if let Err(e) = self.jump_issue(ui.ctx(), i) {
                    self.status = e.to_string();
                }
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{gesture, text_control, tick};
    use egui::{Context, RawInput, Rect};

    fn fixture() -> Result<V> {
        let d = parse(include_str!("../../scripts/compat/checkpoint.json"))?;
        crate::probe::inference::pack_sample(&d, true)
    }

    /// 检查真实画布矩形而非状态字符串，避免把标题百分号或底栏当成进度条。
    fn bars(ctx: &Context, app: &mut App) -> Vec<Rect> {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            ..Default::default()
        };
        let mut frame = ctx.run_ui(raw, |ui| app.ui(ui));
        frame.textures_delta.clear();
        frame
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r)
                    if r.fill == crate::canvas::EXECUTION_FILL
                        && r.rect.intersects(s.clip_rect) =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn progress_instance_click_and_back() -> Result<()> {
        let mut doc = fixture()?;
        let mut copy = list(&doc["nodes"])
            .iter()
            .find(|n| n["id"] == 11)
            .unwrap()
            .clone();
        copy["pos"] = json!([1510, 0]);
        copy["id"] = json!(110);
        doc["nodes"].as_array_mut().unwrap().push(copy);
        let mut app = App::new(doc.clone(), None, String::new());
        let ctx = Context::default();
        tick(&ctx, &mut app, vec![]);
        // 通过真实底栏的文本形状验证步数、节点级估时以及父图进度条同时显示。
        app.event(
            &ctx,
            Event::Progress(
                "110:12:3".into(),
                0.5,
                Some(backend::steps::Counts {
                    value: 4,
                    total: 8,
                    remaining: Some(163),
                }),
            ),
        );
        text_control(&ctx, &mut app, "4/8   50%  ·  本节点约剩 2 分 43 秒", 0.);
        let half = bars(&ctx, &mut app);
        assert_eq!(half.len(), 1);
        app.event(&ctx, Event::Progress("110:12:3".into(), 1., None));
        let full = bars(&ctx, &mut app);
        assert_eq!(full.len(), 1);
        assert!((full[0].width() - 2. * half[0].width()).abs() < 1.);
        let pos = text_control(&ctx, &mut app, "定位执行节点", 0.);
        let previous = (app.canvas.zoom, app.canvas.offset);
        gesture(&ctx, &mut app, pos, pos);
        assert_eq!(app.canvas.prefix.as_deref(), Some("110:12:"));
        assert_eq!(app.canvas.selected, [0]);
        assert_eq!(app.g()["nodes"][0]["id"], 3);
        assert_eq!(bars(&ctx, &mut app).len(), 1);
        app.back();
        assert_eq!(bars(&ctx, &mut app).len(), 1);
        app.back();
        assert_eq!((app.canvas.zoom, app.canvas.offset), previous);
        assert_eq!(app.g()["nodes"][app.canvas.selected[0]]["id"], 110);
        app.navigate(Some(0));
        assert!(bars(&ctx, &mut app).is_empty());
        app.jump_running(&ctx)?;
        app.event(&ctx, Event::Progress("11:12:3".into(), 0.25, None));
        assert!(bars(&ctx, &mut app).is_empty());
        app.jump_running(&ctx)?;
        assert_eq!(app.canvas.prefix.as_deref(), Some("11:12:"));
        app.event(&ctx, Event::Progress("6".into(), 0., None));
        app.jump_running(&ctx)?;
        assert_eq!(app.sub, None);
        assert_eq!(app.g()["nodes"][app.canvas.selected[0]]["id"], 6);
        assert!(bars(&ctx, &mut app).is_empty());
        assert_eq!(app.doc, doc);
        Ok(())
    }

    #[test]
    fn progress_stale_route_preserves_scope() -> Result<()> {
        let mut app = App::new(fixture()?, None, String::new());
        let ctx = Context::default();
        app.active = "11:12:3".into();
        app.jump_running(&ctx)?;
        for id in ["", "11::3", "11:42", "11:12:404", "6:12:3", "11:12:3:"] {
            app.active = id.into();
            assert!(app.jump_running(&ctx).is_err());
            assert_eq!(app.canvas.prefix.as_deref(), Some("11:12:"));
            assert_eq!(app.parents.len(), 2);
        }
        app.doc["nodes"][0]["id"] = json!(11);
        assert!(resolve(&app.doc, "11:12:3").is_err());
        Ok(())
    }
}

#[cfg(test)]
#[path = "failure_tests.rs"]
mod failure_tests;
