//! 任务目录、按 ID 取消与历史恢复。列表不保留工作流或模型参数，只有用户点击
//! “打开”时恢复工作流。预览只保留任务输出清单，网络线程不持有 egui 状态或纹理。
use crate::{
    backend::{self, Event},
    graph::{self, list, text},
};
use anyhow::{Context, Result, ensure};
use egui::{Button, Color32, RichText, Ui};
use serde_json::Value as V;
use std::{
    collections::BTreeMap,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

mod cancellation;
mod detail;
mod movement;
mod removal;
use crate::gallery::history::{Asset, History};

const PAGE: usize = 20;
/// 一条运行占一条 WS，限制并发以免大批量提交时耗尽套接字和解码内存。
pub const LIMIT: usize = 16;

pub struct Batch {
    /// 仅属于本批次的图库候选。doc 仍是原始文档，用于回执到达时核对并发编辑。
    pub pages: Vec<crate::board::draw::Page>,
    // 选区可能在等待入队时改变，后续批次沿用第一次提交时的实例 ID。
    pub targets: Vec<String>,
    pub doc: V,
    pub remaining: usize,
    pub front: bool,
}

/// 队列按实际调度优先级排列。其余视图在后端排序后再分页，防止把
/// 当前 20 项局部排序误当作全库中耗时最长的任务。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Scope {
    #[default]
    All,
    Queue,
    Completed,
    Failed,
    Cancelled,
}
impl Scope {
    const ITEMS: [Self; 5] = [
        Self::All,
        Self::Queue,
        Self::Completed,
        Self::Failed,
        Self::Cancelled,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::All => "全部任务",
            Self::Queue => "执行队列",
            Self::Completed => "已完成",
            Self::Failed => "失败",
            Self::Cancelled => "已取消",
        }
    }
    fn status(self) -> &'static str {
        match self {
            Self::All => "",
            Self::Queue => "in_progress,pending",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Sort {
    #[default]
    Recent,
    Oldest,
    Longest,
    Shortest,
}
impl Sort {
    const ITEMS: [Self; 4] = [Self::Recent, Self::Oldest, Self::Longest, Self::Shortest];
    fn name(self) -> &'static str {
        match self {
            Self::Recent => "最新创建",
            Self::Oldest => "最早创建",
            Self::Longest => "耗时最长",
            Self::Shortest => "耗时最短",
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Query {
    scope: Scope,
    sort: Sort,
    // 原版按工作流顶层 ID 筛选。不能用文件名、实例节点 ID 或本地标签序号替代。
    workflow: Option<String>,
}
impl Query {
    fn path(&self, offset: usize) -> String {
        if self.scope == Scope::Queue {
            // 此接口不提供按优先级的服务端排序。仅取所有在途记录的摘要，
            // 不含完整工作流，排序后再截取当前页。
            return format!("/api/jobs?status={}", self.scope.status());
        }
        let mut path = format!("/api/jobs?limit={PAGE}&offset={offset}");
        if self.scope != Scope::All {
            path.push_str("&status=");
            path.push_str(self.scope.status());
        }
        path.push_str(match self.sort {
            Sort::Recent => "",
            Sort::Oldest => "&sort_by=created_at&sort_order=asc",
            Sort::Longest => "&sort_by=execution_duration&sort_order=desc",
            Sort::Shortest => "&sort_by=execution_duration&sort_order=asc",
        });
        if let Some(id) = &self.workflow {
            path.push('&');
            path.push_str(
                &url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("workflow_id", id)
                    .finish(),
            );
        }
        path
    }
}
/// 运行中优先，等待项按后端堆使用的 (priority, prompt_id) 排序。
/// 置顶请求通常是负优先级。旧接口返回堆的内部数组，不能直接按下标显示。
fn queue_order(rows: &mut [Row]) {
    rows.sort_by(|a, b| {
        (a.status != "in_progress")
            .cmp(&(b.status != "in_progress"))
            .then_with(|| a.priority.total_cmp(&b.priority))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// 快捷键只取消查询时在本窗口跟踪且正在执行的唯一任务。即使此后执行项
/// 发生变化，取消接口仍然以旧 ID 为目标，绝不退回全局 /interrupt。
pub fn interrupt_owned(base: &str, ids: &[String]) -> Result<Event> {
    let jobs = backend::get(
        &backend::http(),
        &format!("{base}/api/jobs?status=in_progress"),
    )?;
    let mut active = list(&jobs["jobs"])
        .iter()
        .filter(|j| j["status"] == "in_progress" && ids.iter().any(|id| j["id"] == *id));
    let id = text(&active.next().context("本窗口没有正在执行的任务")?["id"]);
    ensure!(
        active.next().is_none(),
        "多个任务同时执行，请在任务面板选择"
    );
    backend::cancel(base, id)
}
#[derive(Default)]
struct Page {
    order: Vec<String>,
    rows: Vec<Row>,
    total: usize,
    legacy: bool,
}
struct Row {
    detail: detail::Detail,
    id: String,
    status: String,
    priority: f64,
    seconds: Option<f64>,
    output: String,
    preview: Option<String>,
    // 点击时沿用列表中的代表图。任务可能包含多个节点和重复文件。
    inspect: Option<(Asset, bool)>,
}
impl Row {
    fn live(&self) -> bool {
        matches!(self.status.as_str(), "pending" | "in_progress")
    }
    fn label(&self) -> (&str, Color32) {
        let muted = Color32::from_gray(170);
        match self.status.as_str() {
            "completed" => ("已完成", Color32::from_rgb(110, 216, 180)),
            "in_progress" => ("运行中", Color32::from_rgb(116, 182, 255)),
            "pending" => ("等待中", Color32::from_rgb(246, 200, 115)),
            "failed" => ("失败", Color32::from_rgb(249, 146, 138)),
            "cancelled" => ("已取消", muted),
            _ => ("未知", muted),
        }
    }
}
/// 旧版只提供包含完整图的历史，限制一次读取的条数，避免刷新时重复传输整个库。
fn legacy(agent: &ureq::Agent, base: &str, query: Query) -> Result<Page> {
    let q = backend::get(agent, &format!("{base}/queue"))?;

    let mut rows = vec![];
    for (key, state) in [
        ("queue_running", "in_progress"),
        ("queue_pending", "pending"),
    ] {
        for task in list(&q[key]) {
            rows.push(Row {
                detail: detail::Detail::default(),
                id: text(&task[1]).into(),
                status: state.into(),
                priority: task[0].as_f64().unwrap_or(f64::INFINITY),
                seconds: None,
                output: String::new(),
                preview: None,
                inspect: None,
            });
        }
    }
    queue_order(&mut rows);
    let h = if query.scope == Scope::Queue {
        serde_json::json!({})
    } else {
        backend::get(agent, &format!("{base}/history?max_items={PAGE}"))?
    };
    for (id, entry) in h.as_object().context("无法读取历史记录")?.iter().rev() {
        let status = if list(&entry["status"]["messages"])
            .iter()
            .any(|m| m[0] == "execution_interrupted")
        {
            "cancelled"
        } else if entry["status"]["status_str"] == "error" {
            "failed"
        } else {
            "completed"
        };
        let assets = Asset::outputs(base, &entry["outputs"]);
        let multiple = assets.len() > 1;
        let primary = assets.into_iter().next();
        rows.push(Row {
            detail: detail::Detail::default(),
            id: id.clone(),
            status: status.into(),
            priority: f64::INFINITY,
            seconds: None,
            output: String::new(),
            preview: primary
                .as_ref()
                .filter(|a| a.still())
                .map(|a| a.url.clone()),
            inspect: primary.map(|a| (a, multiple)),
        });
    }
    rows.retain(|r| {
        backend::valid_id(&r.id)
            && (query.scope == Scope::All
                || (query.scope == Scope::Queue && r.live())
                || query.scope.status() == r.status)
    });
    Ok(Page {
        total: rows.len(),
        order: vec![],
        rows,
        legacy: true,
    })
}

fn fetch(base: &str, offset: usize, query: Query) -> Result<Page> {
    let agent = backend::http();
    let v = match backend::get(&agent, &format!("{base}{}", query.path(offset))) {
        Err(e)
            if matches!(
                e.downcast_ref::<ureq::Error>(),
                Some(ureq::Error::StatusCode(404))
            ) =>
        {
            ensure!(query.workflow.is_none(), "旧版服务不支持当前工作流筛选");
            return legacy(&agent, base, query);
        }
        other => other?,
    };
    // 有些旧服务忽略未知查询参数。列表若混入不属于当前图的任务，不展示、
    // 不允许管理，也不能把当前页的本地过滤冒充服务端分页后的准确总数。
    if let Some(workflow) = &query.workflow {
        ensure!(
            list(&v["jobs"])
                .iter()
                .all(|j| j["workflow_id"].as_str() == Some(workflow.as_str())),
            "服务未按工作流 ID 筛选，请取消筛选后重试"
        );
    }
    let mut rows: Vec<Row> = v["jobs"]
        .as_array()
        .context("后端返回的任务列表格式无效")?
        .iter()
        .filter_map(|j| {
            let id = text(&j["id"]);
            let seconds = j["execution_end_time"]
                .as_u64()
                .zip(j["execution_start_time"].as_u64())
                .map(|(end, start)| end.saturating_sub(start) as f64 / 1000.);
            let count = j["previewable_outputs_count"].as_u64().unwrap_or(0);
            let output = match count {
                _ if j["preview_output"]["content"].is_string() => {
                    // 不把多行原文塞进任务条目。点击后才展开详情，空字符串也可查看。
                    let value = text(&j["preview_output"]["content"]);
                    let line: String = value
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(96)
                        .collect();
                    if line.is_empty() {
                        "文本输出".into()
                    } else {
                        line
                    }
                }
                0 => String::new(),
                1 => text(&j["preview_output"]["filename"]).into(),
                _ => format!("{count} 个预览输出"),
            };
            let desc = &j["preview_output"];
            let asset = Asset::read(base, &graph::key(&desc["nodeId"]), desc);
            let multiple = j["outputs_count"].as_u64().unwrap_or(count) > 1;
            backend::valid_id(id).then(|| Row {
                detail: detail::Detail::read(j),
                preview: asset.as_ref().filter(|a| a.still()).map(|a| a.url.clone()),
                inspect: asset.map(|a| (a, multiple)),
                id: id.into(),
                status: text(&j["status"]).into(),
                priority: j["priority"].as_f64().unwrap_or(f64::INFINITY),
                seconds,
                output,
            })
        })
        .collect();
    let mut order = vec![];
    let total = if query.scope == Scope::Queue {
        rows.retain(Row::live);
        ensure!(
            v["pagination"]["total"]
                .as_u64()
                .is_none_or(|n| n == rows.len() as u64),
            "服务端未返回完整队列，无法确定执行顺序"
        );
        queue_order(&mut rows);
        order = movement::snapshot(&rows);
        let total = rows.len();
        rows = rows.into_iter().skip(offset).take(PAGE).collect();
        total
    } else {
        v["pagination"]["total"]
            .as_u64()
            .unwrap_or(rows.len() as u64) as usize
    };
    Ok(Page {
        order,
        rows,
        total,
        legacy: false,
    })
}

/// 历史元组第 4 项可能缺少 extra_pnginfo（例如直接调用 API）。
/// 优先验证原画布，仅在缺省时使用第 3 项的执行图。移除整份 prompt
/// 后才让结果读取线程取得数据，避免延长大图和输入参数的寿命。
fn history_document(mut entry: V) -> Result<Event> {
    let mut prompt = entry
        .as_object_mut()
        .and_then(|o| o.remove("prompt"))
        .context("任务没有保存工作流")?;
    let videos = crate::video_edit::reference::Tags::read(&prompt[2], &entry);
    let data = if let Some(workflow) = prompt
        .pointer_mut("/3/extra_pnginfo/workflow")
        .filter(|w| !w.is_null())
    {
        graph::validate(workflow.take())?
    } else {
        let api = prompt.get_mut(2).context("该任务缺少画布和执行图")?.take();
        ensure!(
            crate::api_import::is_api(&api) && api.as_object().is_some_and(|m| !m.is_empty()),
            "该任务缺少有效的 API 执行图"
        );
        api
    };
    Ok(Event::History(data, entry, videos))
}

/// 不信任后端提供的本地路径，也绝不向 /prompt 重发历史任务。
pub fn history(base: &str, id: &str) -> Result<Event> {
    ensure!(backend::valid_id(id), "无效任务 ID");
    let mut h = backend::get(&backend::http(), &format!("{base}/history/{id}"))?;
    history_document(h.get_mut(id).context("历史记录已过期")?.take())
}

/// 同一输出常被 ComfyUI 缓存命中，多条历史共用一份预览。仅保留当前页，
/// 包括失败结果（例如过期的临时文件），防止刷新列表时反复下载。
#[derive(Default)]
pub(crate) struct Thumbs {
    loaded: BTreeMap<String, Option<egui::TextureHandle>>,
    pending: Option<Receiver<(String, Option<egui::ColorImage>)>>,
}
impl Thumbs {
    fn store(&mut self, ctx: &egui::Context, url: String, pixels: Option<egui::ColorImage>) {
        self.loaded.insert(
            url,
            pixels.map(|p| ctx.load_texture("history", p, egui::TextureOptions::LINEAR)),
        );
    }
    fn poll(&mut self, ctx: &egui::Context, page: &Page) {
        self.poll_visible(
            ctx,
            "",
            page.rows.iter().filter_map(|r| r.preview.as_deref()),
        );
    }

    pub(crate) fn texture(&self, url: &str) -> Option<&egui::TextureHandle> {
        self.loaded.get(url)?.as_ref()
    }

    /// 素材侧栏可能包含数万项，仅为视口中的文件排队。任务页继续缓存整页。
    pub(crate) fn poll_visible<'a>(
        &mut self,
        ctx: &egui::Context,
        owner: &str,
        mut urls: impl Iterator<Item = &'a str> + Clone,
    ) {
        if let Some(rx) = self.pending.take() {
            match rx.try_recv() {
                Ok((url, img)) => self.store(ctx, url, img),
                Err(mpsc::TryRecvError::Empty) => self.pending = Some(rx),
                Err(_) => {}
            }
        }
        self.loaded.retain(|url, _| urls.clone().any(|v| v == url));
        // 每次最多解码一个，翻页或关闭时不会留下整页的后台下载。
        if self.pending.is_none()
            && let Some(url) = urls
                .find(|url| !self.loaded.contains_key(*url))
                .map(str::to_owned)
        {
            let (tx, rx) = mpsc::channel();
            self.pending = Some(rx);
            let owner = owner.to_owned();
            std::thread::spawn(move || {
                let img = backend::scoped_thumbnail(&url, &owner).ok();
                let _ = tx.send((url, img));
            });
        }
        if self.pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}
pub enum Action {
    Cancel(String),
    Restore(String),
    StopBatch,
}
#[derive(Default)]
pub struct Drawer {
    pub open: bool,
    offset: usize,
    query: Query,
    page: Page,
    expanded: Option<String>,
    thumbs: Thumbs,
    pub(crate) viewer: Option<Box<History>>,
    #[cfg(test)]
    pub(crate) preview_hit: Option<egui::Pos2>,
    cancel: cancellation::Selection,
    movement: movement::Movement,
    removal: removal::Removal,
    pending: Option<Receiver<Result<Page>>>,
    updated: Option<Instant>,
    error: String,
}
impl Drawer {
    /// 关闭时清除尚未确认的选择。已发出的请求继续等待回执，重新展开后不重复提交。
    pub fn close(&mut self) {
        self.open = false;
        self.viewer = None;
        self.cancel.clear();
        self.removal.reset();
        self.movement.clear();
        self.expanded = None;
    }

    /// 丢弃缩略图和旧下载接收端，保留历史列表、页码与后端任务。
    pub fn clear_previews(&mut self) {
        self.thumbs = Thumbs::default();
        self.viewer = None;
    }
    #[cfg(test)]
    pub(crate) fn removal_hit(&self, id: &str) -> Option<egui::Pos2> {
        self.removal.hits.get(id).copied()
    }
    #[cfg(test)]
    pub(crate) fn test_history_ids(&self) -> Vec<&str> {
        self.page.rows.iter().map(|r| r.id.as_str()).collect()
    }
    #[cfg(test)]
    pub fn test_queue(&mut self, ctx: &egui::Context, base: &str) -> Result<Vec<String>> {
        self.select(Query {
            scope: Scope::Queue,
            ..Default::default()
        });
        self.preload(ctx, base)?;
        Ok(self.page.rows.iter().map(|r| r.id.clone()).collect())
    }
    pub fn thumbnail_count(&self) -> usize {
        self.thumbs.loaded.values().flatten().count()
    }
    /// 仅在 CLI 离屏截图前同步预载。窗口内始终异步读取。
    pub fn preload(&mut self, ctx: &egui::Context, base: &str) -> Result<()> {
        self.page = fetch(base, 0, self.query.clone())?;
        for url in self.page.rows.iter().filter_map(|r| r.preview.as_ref()) {
            if !self.thumbs.loaded.contains_key(url) {
                self.thumbs
                    .store(ctx, url.clone(), backend::job_thumbnail(url).ok());
            }
        }
        self.open = true;
        self.updated = Some(Instant::now());
        Ok(())
    }
    /// 查询条件改变时抛弃旧接收端，迟到的上一页响应不会污染新筛选。
    fn select(&mut self, query: Query) {
        self.cancel.clear();
        self.removal.reset();
        self.movement.clear();
        self.expanded = None;
        self.query = query;
        self.offset = 0;
        self.pending = None;
        self.page = Page {
            legacy: self.page.legacy,
            ..Default::default()
        };
        self.error.clear();
        self.refresh();
    }
    pub fn refresh(&mut self) {
        self.updated = None;
    }
    fn poll(&mut self, ui: &Ui, base: &str) {
        if let Some(rx) = &self.pending {
            let result = match rx.try_recv() {
                Ok(r) => Some(r),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(_) => Some(Err(anyhow::anyhow!("任务列表线程已退出"))),
            };
            if let Some(result) = result {
                self.pending = None;
                self.updated = Some(Instant::now());
                match result {
                    Ok(page) => {
                        self.error.clear();
                        if self.offset > 0 && self.offset >= page.total {
                            self.offset = 0;
                            self.refresh();
                        }
                        self.page = page;
                    }
                    Err(e) => self.error = format!("{e:#}"),
                }
            }
        }
        // 旧接口每次都会传输工作流，降低刷新频率。关闭面板时完全停止刷新。
        let interval = Duration::from_secs(if self.page.legacy || !self.error.is_empty() {
            10
        } else {
            3
        });
        let wait = self
            .updated
            .map_or(Duration::ZERO, |t| interval.saturating_sub(t.elapsed()));
        if wait.is_zero() && self.pending.is_none() {
            let (tx, rx) = mpsc::channel();
            let base = base.to_owned();
            let offset = self.offset;
            let query = self.query.clone();
            self.pending = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(fetch(&base, offset, query));
            });
        }
        ui.ctx().request_repaint_after(if self.pending.is_some() {
            Duration::from_millis(100)
        } else {
            wait
        });
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        base: &str,
        runs: &BTreeMap<u64, String>,
        pending: bool,
        remaining: usize,
        workflow: &str,
    ) -> Option<Action> {
        // 标签切换可能发生在抽屉关闭期间。接收网络回执之前先丢弃上一标签的
        // 选择、写入确认及读请求。缺少有效 ID 的文档退回未筛选状态。
        let current = (!workflow.trim().is_empty()
            && workflow.len() <= 256
            && !workflow.chars().any(char::is_control))
        .then_some(workflow);
        if self.query.workflow.is_some() && self.query.workflow.as_deref() != current {
            self.select(Query {
                workflow: current.map(str::to_owned),
                ..self.query.clone()
            });
        }
        // 取消前已开始的查询可能仍包含已撤销的任务，废弃旧接收端。
        if self.cancel.received(ui.ctx()) {
            self.pending = None;
            self.page.rows.clear();
            self.refresh();
        }
        if !self.history_replay() {
            self.poll(ui, base);
        }
        self.thumbs.poll(ui.ctx(), &self.page);
        #[cfg(test)]
        {
            self.preview_hit = None;
        }
        let mut action = None;
        ui.add_space(8.);
        ui.horizontal(|ui| {
            ui.heading("任务与历史");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("关闭").clicked() {
                    self.close();
                }
                if ui
                    .add_enabled(self.pending.is_none(), Button::new("刷新"))
                    .clicked()
                {
                    self.refresh();
                }
            });
        });
        ui.add_space(6.);
        ui.horizontal(|ui| {
            ui.weak(format!("本窗口跟踪 {} 项", runs.len()));
            if remaining > 0 && ui.button(format!("停止追加 {remaining} 项")).clicked() {
                action = Some(Action::StopBatch);
            }
            if self.pending.is_some() {
                ui.weak("读取中…");
            }
        });
        let mut query = self.query.clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            egui::ComboBox::from_id_salt("job-scope")
                .width(108.)
                .selected_text(query.scope.name())
                .show_ui(ui, |ui| {
                    for scope in Scope::ITEMS {
                        ui.selectable_value(&mut query.scope, scope, scope.name());
                    }
                });
            if query.scope == Scope::Queue {
                ui.weak("按执行顺序")
                    .on_hover_text("先显示运行中的任务，等待任务按服务端优先级排列");
            } else if !self.page.legacy {
                egui::ComboBox::from_id_salt("job-sort")
                    .width(108.)
                    .selected_text(query.sort.name())
                    .show_ui(ui, |ui| {
                        for sort in Sort::ITEMS {
                            ui.selectable_value(&mut query.sort, sort, sort.name());
                        }
                    });
            }
        });
        if query.scope == Scope::Queue {
            // 只有完整队列可以显示真实位置，亦是原子调序的必要条件。
            query.workflow = None;
        } else if !self.page.legacy
            && let Some(id) = current
        {
            let mut selected = query.workflow.is_some();
            if ui
                .checkbox(&mut selected, "仅当前工作流")
                .on_hover_text(format!("按后端保存的工作流 ID 筛选 · {id}"))
                .changed()
            {
                query.workflow = selected.then(|| id.to_owned());
            }
        }
        if query != self.query {
            self.select(query);
            ui.ctx().request_repaint();
        }
        if self.query.scope == Scope::Queue {
            ui.weak("Shift 点运行可优先排队").on_hover_text(
                "Ctrl+Shift+Enter 优先排队 · Ctrl+Alt+Enter 中断本窗口正在执行的任务",
            );
        }
        if self.query.scope == Scope::Queue && !self.page.legacy {
            self.movement
                .controls(ui, base, &self.page.order, runs, self.error.is_empty());
            if self.movement.idle() {
                self.cancel
                    .controls(ui, base, &self.page.rows, runs, self.error.is_empty());
            } else {
                self.cancel.clear();
            }
        } else {
            self.cancel.clear();
        }
        if self.query.scope != Scope::Queue {
            self.removal
                .controls(ui, base, &self.page.rows, runs, self.error.is_empty());
        }
        if !self.error.is_empty() {
            ui.colored_label(Color32::LIGHT_RED, &self.error);
        }
        if self.page.legacy {
            ui.weak(if self.query.scope == Scope::Queue {
                "兼容模式 · 实时队列".to_owned()
            } else {
                format!("兼容模式 · 最近 {PAGE} 项历史")
            });
        } else if self.page.total > 0 && !self.page.rows.is_empty() {
            ui.horizontal(|ui| {
                ui.small(format!(
                    "{}–{} / {}",
                    self.offset + 1,
                    self.offset + self.page.rows.len(),
                    self.page.total
                ));
                if ui
                    .add_enabled(
                        self.offset > 0 && self.pending.is_none(),
                        Button::new("上一页"),
                    )
                    .clicked()
                {
                    self.cancel.clear();
                    self.removal.reset();
                    self.movement.clear();
                    self.expanded = None;
                    self.offset = self.offset.saturating_sub(PAGE);
                    self.page.rows.clear();
                    self.refresh();
                }
                if ui
                    .add_enabled(
                        self.offset + PAGE < self.page.total && self.pending.is_none(),
                        Button::new("下一页"),
                    )
                    .clicked()
                {
                    self.cancel.clear();
                    self.removal.reset();
                    self.movement.clear();
                    self.expanded = None;
                    self.offset += PAGE;
                    self.page.rows.clear();
                    self.refresh();
                }
            });
        } else if self.pending.is_none() && self.error.is_empty() {
            ui.label("暂无记录");
        }
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt(("jobs", self.offset, &self.query))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, row) in self.page.rows.iter().enumerate() {
                    let (label, color) = row.label();
                    let label = if row.status == "pending" && row.priority < 0. {
                        "优先等待"
                    } else {
                        label
                    };
                    let label = if self.query.scope == Scope::Queue {
                        format!("{} · {label}", self.offset + index + 1)
                    } else {
                        label.to_string()
                    };
                    let owned = runs.values().any(|id| id == &row.id);
                    ui.add_space(6.);
                    // 刷新会改变行序。按下和释放若跨越刷新，控件仍绑定原任务。
                    ui.push_id((&row.id, &row.status), |ui| {
                        ui.horizontal(|ui| {
                            if self.query.scope == Scope::Queue
                                && !self.page.legacy
                                && row.live()
                                && self.movement.idle()
                                && owned
                            {
                                self.cancel.checkbox(ui, row);
                            }
                            self.removal.checkbox(ui, row, runs);
                            if let Some((asset, multiple)) = &row.inspect
                                && !row.live()
                            {
                                let response = if let Some(Some(tex)) = row
                                    .preview
                                    .as_ref()
                                    .and_then(|url| self.thumbs.loaded.get(url))
                                {
                                    let size = tex.resolution_vec2();
                                    let size = size * (66. / size.x).min(52. / size.y);
                                    ui.add(
                                        egui::Image::new((tex.id(), size))
                                            .sense(egui::Sense::click()),
                                    )
                                } else {
                                    // 视频和超过缩略图预算的静态图仍可按需打开。
                                    ui.button(if asset.textual() { "文本" } else { "预览" })
                                };
                                #[cfg(test)]
                                if self.preview_hit.is_none() {
                                    self.preview_hit = Some(response.rect.center());
                                }
                                if response
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text("查看本次任务的输出，不切换画布")
                                    .clicked()
                                {
                                    self.viewer = Some(Box::new(History::request(
                                        base,
                                        &row.id,
                                        asset.clone(),
                                        *multiple,
                                    )));
                                    ui.ctx().request_repaint();
                                }
                            }
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(label).strong().color(color));
                                    if ui
                                        .link(
                                            RichText::new(&row.id[..row.id.len().min(8)])
                                                .monospace(),
                                        )
                                        .on_hover_text(format!("{}\n点击查看任务详情", row.id))
                                        .clicked()
                                    {
                                        self.expanded = (self.expanded.as_ref() != Some(&row.id))
                                            .then(|| row.id.clone());
                                    }
                                    if let Some(s) = row.seconds
                                        && ui.available_width() > 91.
                                    {
                                        ui.small(format!("{s:.2} s"));
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if row.live() {
                                                if owned
                                                    && ui
                                                        .add_enabled(
                                                            self.cancel.idle()
                                                                && self.movement.idle(),
                                                            Button::new("取消"),
                                                        )
                                                        .clicked()
                                                {
                                                    action = Some(Action::Cancel(row.id.clone()));
                                                }
                                                if owned
                                                    && row.status == "pending"
                                                    && self.query.scope == Scope::Queue
                                                    && self.error.is_empty()
                                                    && self.cancel.idle()
                                                {
                                                    self.movement.button(
                                                        ui,
                                                        &self.page.order,
                                                        &row.id,
                                                        base,
                                                    );
                                                }
                                            } else if ui
                                                .add_enabled(!pending, Button::new("打开"))
                                                .on_hover_text("恢复工作流和输出，不执行")
                                                .clicked()
                                            {
                                                action = Some(Action::Restore(row.id.clone()));
                                            }
                                        },
                                    );
                                });
                                if self.expanded.as_ref() == Some(&row.id) {
                                    row.detail.show(ui, &row.id);
                                }
                                if !row.output.is_empty() {
                                    ui.add(
                                        egui::Label::new(RichText::new(&row.output).small().weak())
                                            .truncate(),
                                    );
                                }
                            });
                        });
                    });
                    ui.add_space(5.);
                    ui.separator();
                }
            });
        action
    }
}

#[cfg(test)]
pub fn test_sorted_history(base: &str, ids: &[String]) -> Result<()> {
    let cancelled = fetch(
        base,
        0,
        Query {
            scope: Scope::Cancelled,
            ..Default::default()
        },
    )?;
    assert!(cancelled.rows.iter().any(|r| r.id == ids[0]));
    for sort in Sort::ITEMS {
        let page = fetch(
            base,
            0,
            Query {
                scope: Scope::Completed,
                sort,
                workflow: None,
            },
        )?;
        assert!(page.rows.iter().all(|r| r.status == "completed"));
        if sort == Sort::Recent {
            assert!(
                ids[1..]
                    .iter()
                    .all(|id| page.rows.iter().any(|r| r.id == *id))
            );
        }
        let durations = page.rows.iter().filter_map(|r| r.seconds);
        if sort == Sort::Shortest {
            assert!(durations.is_sorted());
        } else if sort == Sort::Longest {
            assert!(durations.rev().is_sorted());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queue_filter_sorts_all_rows_before_paging() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            // 返回跨页的乱序堆、负优先级和一个正在执行的任务。
            let mut rows: Vec<_> = (0..25)
                .rev()
                .map(|i| serde_json::json!({"id":format!("p{i}"),"status":"pending","priority":i}))
                .collect();
            rows.push(serde_json::json!({"id":"urgent","priority":-8,"status":"pending"}));
            rows.push(serde_json::json!({"id":"active","priority":50,"status":"in_progress"}));
            let body = serde_json::json!({"jobs":rows,"pagination":{"total":27}}).to_string();
            for _ in 0..2 {
                let (mut conn, _) = listener.accept().unwrap();
                let mut req = BufReader::new(&conn).lines();
                assert_eq!(
                    req.next().unwrap().unwrap(),
                    "GET /api/jobs?status=in_progress,pending HTTP/1.1"
                );
                for line in req {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                write!(conn,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        let query = Query {
            scope: Scope::Queue,
            sort: Sort::Longest,
            workflow: None,
        };
        let first = fetch(&base, 0, query.clone()).unwrap();
        let next = fetch(&base, PAGE, query).unwrap();
        worker.join().unwrap();
        assert_eq!(first.total, 27);
        assert_eq!(first.order.len(), 26);
        assert_eq!(next.order, first.order);
        assert_eq!(first.order[0], "urgent");
        assert_eq!(first.rows.len(), PAGE);
        assert_eq!(
            [&first.rows[0].id[..], &first.rows[1].id[..]],
            ["active", "urgent"]
        );
        assert_eq!(first.rows[19].id, "p17");
        assert_eq!(next.rows[0].id, "p18");
        assert_eq!(next.rows.len(), 7);
        let (tx, rx) = mpsc::channel();
        let mut drawer = Drawer {
            offset: PAGE,
            pending: Some(rx),
            page: next,
            ..Default::default()
        };
        drawer.select(Query {
            scope: Scope::Failed,
            sort: Sort::Oldest,
            workflow: None,
        });
        assert!(tx.send(Ok(first)).is_err());
        assert_eq!(drawer.offset, 0);
        assert_eq!(
            drawer.query.path(drawer.offset),
            "/api/jobs?limit=20&offset=0&status=failed&sort_by=created_at&sort_order=asc"
        );
        assert!(drawer.page.rows.is_empty());
    }
    /// 标签切换时，即使 ID 带非 ASCII 字符或查询分隔符也只能形成一个参数。
    /// 切换之前发出的 HTTP 回执不能覆盖新图，并且先丢弃旧历史的操作选择。
    #[test]
    fn workflow_filter_follows_active_document_and_drops_old_receipts() {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel();
        let mut d = Drawer {
            open: true,
            offset: PAGE,
            pending: Some(rx),
            query: Query {
                workflow: Some("old".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        d.history_sample();
        let current = "图 &sort_order=desc+42";
        let _ = ctx.run_ui(Default::default(), |ui| {
            d.show(
                ui,
                "http://127.0.0.1:1",
                &BTreeMap::new(),
                false,
                0,
                current,
            );
        });
        assert!(tx.send(Ok(Page::default())).is_err());
        assert_eq!(d.offset, 0);
        assert!(d.page.rows.is_empty());
        let path = d.query.path(d.offset);
        assert_eq!(
            path,
            "/api/jobs?limit=20&offset=0&workflow_id=%E5%9B%BE+%26sort_order%3Ddesc%2B42"
        );
        let _ = ctx.run_ui(Default::default(), |ui| {
            d.show(ui, "http://127.0.0.1:1", &BTreeMap::new(), false, 0, "");
        });
        assert!(d.query.workflow.is_none());
    }

    #[test]
    fn task_paths_are_single_segments() {
        assert!(backend::valid_id("aB3-54"));
        for id in ["", "../other", "a/b", "?all", "%2F", " task"] {
            assert!(!backend::valid_id(id));
            assert!(history("http://localhost", id).is_err());
        }
    }

    #[test]
    fn legacy_list_is_read_only_and_newest_first() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            for (path, code, body) in [
                ("/api/jobs?limit=20&offset=0", 404, "{}"),
                (
                    "/queue",
                    200,
                    r#"{"queue_running":[[0,"running"]],"queue_pending":[[1,"waiting"]]}"#,
                ),
                (
                    "/history?max_items=20",
                    200,
                    r#"{"a":{},"b":{"status":{"status_str":"error"}}}"#,
                ),
            ] {
                let (mut conn, _) = listener.accept().unwrap();
                let mut req = BufReader::new(&conn).lines();
                assert_eq!(req.next().unwrap().unwrap(), format!("GET {path} HTTP/1.1"));
                for line in req {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                write!(conn,"HTTP/1.1 {code} Test\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        let page = fetch(&base, 0, Query::default()).unwrap();
        worker.join().unwrap();
        assert!(page.legacy);
        assert_eq!(
            page.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["running", "waiting", "b", "a"]
        );
        assert_eq!(page.rows[2].status, "failed");
    }
}

#[cfg(test)]
mod embedded_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn embedded_history_collision_and_precedence() -> Result<()> {
        let n = json!({"class_type":"FakeOutput","inputs":{}});
        let api = json!({"2_6":n,"2:6":n,"2_6_":n});
        let mut entry = json!({"prompt":[0,"test",api,{}],"outputs":{
            "2_6":{"text":["original"]},"2:6":{"images":[{"filename":"nested.png"}]},
            "2_6_":{"text":["reserved"]},"2_6__":{"text":["unknown"]}
        }});
        let Event::History(data, mut result, _) = history_document(entry.clone())? else {
            unreachable!()
        };
        assert!(result.get("prompt").is_none());
        let doc = crate::api_import::restore_history(&data, &json!({}), &mut result)?;
        assert_eq!(doc["nodes"].as_array().unwrap().len(), 3);
        assert_eq!(
            result["outputs"]["2_6__"]["images"][0]["filename"],
            "nested.png"
        );
        assert_eq!(result["outputs"]["2_6"]["text"][0], "original");
        assert_eq!(result["outputs"]["2_6_"]["text"][0], "reserved");
        assert_eq!(result["outputs"].as_object().unwrap().len(), 3);
        let original = graph::parse(crate::SAMPLE)?;
        entry["prompt"][3]["extra_pnginfo"] = json!({"workflow":original});
        let Event::History(doc, _, _) = history_document(entry.clone())? else {
            unreachable!()
        };
        assert_eq!(doc, original);
        entry["prompt"][3]["extra_pnginfo"]["workflow"] = json!({});
        assert!(history_document(entry).is_err());
        assert!(history_document(json!({"prompt":[1,"id",{},{}]})).is_err());
        println!(
            "embedded_collision image=match text=match unknown=ignored workflow=preferred malformed=rejected"
        );
        Ok(())
    }
}
