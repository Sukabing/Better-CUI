//! 固定图库选图器。窗口持有草稿和当前页缩略图，确认时才作为一次编辑
//! 写回。取消、翻页与切换文档直接释放接收端，迟到的响应无法改动新页面。
#[cfg(test)]
mod run_tests;
mod tags;
mod viewer;
use super::filter::Filter;
use super::posts::{self, Format, Post, Query};
use super::settings::Settings;
use crate::{backend, graph::*};
use anyhow::{Context as _, Result, ensure};
use egui::{Color32 as C, Context, TextureHandle, vec2};
use serde_json::Value as V;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
};

// 只由运行按钮创建，不接受工作流属性或历史记录恢复的自动提交授权。
enum Automatic {
    Waiting,
    Ready(V),
}
enum Message {
    Candidates(V),
    Page(Vec<Post>, bool),
    Thumb(usize, Option<egui::ColorImage>),
    Failure,
}
struct Request {
    rx: Receiver<Message>,
    cancelled: Arc<AtomicBool>,
}
impl Drop for Request {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

/// 仅由用户点击运行触发。不会从工作流属性恢复这一授权。
struct Run {
    prompts_only: bool,
    id: String,
    repeat: usize,
    front: bool,
    number: usize,
    total: usize,
    // 只在打开窗口时格式化，避免长实例路径在每一帧重复分配。
    scope: Option<(String, String)>,
    count: usize,
    seed: u64,
    policy: &'static str,
}

pub struct Picker {
    run: Option<Run>,
    automatic: Option<Automatic>,
    pub slot: usize,
    pub(crate) conversion: Option<super::conversion::Plan>,
    base: String,
    original_filter: Filter,
    saved: Option<Result<Settings>>,
    loaded: bool,
    pub(crate) page_draw: bool,
    /// 仅单次整图且有唯一的历史文本时显示。按钮本身不能触发查询或提交。
    pub(crate) prompt_copy: bool,
    hints: super::suggest::Hints,
    query: Query,
    active: Option<Query>,
    format: Format,
    page: u32,
    has_next: bool,
    request: Option<Request>,
    items: Vec<Post>,
    edits: tags::Edits,
    viewer: viewer::Viewer,
    textures: Vec<Option<TextureHandle>>,
    // 选图按页码和页内顺序输出，与原版读取网格顺序一致，跨页不保留图片。
    chosen: BTreeMap<(u32, usize, String), Post>,
    status: String,
    failed: usize,
}
pub enum Outcome {
    Pending,
    Cancel,
    SaveFilter,
    SaveQuery,
    DrawPage,
    RunPage,
    ReviewPrompt,
    Apply(bool),
    UseSaved,
}

impl Picker {
    pub fn new(base: &str, slot: usize, node: &V) -> Self {
        let filter = Filter::read(&node["widgets_values"][slot + 1]);
        Self {
            slot,
            run: None,
            automatic: None,
            conversion: None,
            saved: (slot == super::conversion::SELECTION).then(|| Settings::read(node)),
            loaded: false,
            page_draw: false,
            prompt_copy: false,
            base: base.to_owned(),
            original_filter: filter.clone(),
            hints: Default::default(),
            query: Query {
                filter,
                ..Default::default()
            },
            active: None,
            format: Default::default(),
            page: 1,
            has_next: false,
            request: None,
            items: vec![],
            edits: Default::default(),
            viewer: Default::default(),
            textures: vec![],
            chosen: Default::default(),
            status: "输入标签，多个标签用逗号分隔。".into(),
            failed: 0,
        }
    }

    /// 浏览已保存的条件不等于同意联网。保持补全关闭，直到显式搜索。
    pub(crate) fn for_run(
        &mut self,
        (n, links): (&V, &V),
        repeat: usize,
        front: bool,
        number: usize,
        total: usize,
        targets: &[String],
    ) -> Result<()> {
        ensure!(
            self.page_draw && self.conversion.is_none(),
            "当前节点不能临时抽取"
        );
        let settings = self
            .saved
            .as_ref()
            .context("未找到图库条件")?
            .as_ref()
            .map_err(|e| anyhow::anyhow!("无法载入图库条件 · {e}"))?;
        let v = &n["widgets_values"];
        let count = v[1].as_u64().context("抽取数量无效")?;
        ensure!(
            (1..=posts::LIMIT as u64).contains(&count),
            "单页抽取数量必须在 1 到 {} 之间",
            posts::LIMIT
        );
        self.query = settings.query.clone();
        self.format.categories = settings.categories;
        self.loaded = true;
        self.run = Some(Run {
            prompts_only: super::draw::prompts_only(n, links),
            id: key(&n["id"]),
            repeat,
            front,
            number,
            total,
            scope: (!targets.is_empty()).then(|| {
                let shown = targets
                    .iter()
                    .take(3)
                    .map(|id| format!("#{id}"))
                    .collect::<Vec<_>>()
                    .join("、");
                let more = if targets.len() > 3 { "…" } else { "" };
                (
                    format!("仅运行所选 {} 个输出及上游 · {shown}{more}", targets.len()),
                    targets.join("、"),
                )
            }),
            count: count as usize,
            seed: v[2].as_u64().context("种子无效")?,
            policy: super::draw::seed_policy(&v[3])?,
        });
        self.status = "核对分级后可直接抽取，或先搜索预览".into();
        Ok(())
    }

    /// 和自动抽取一样，先排除不可用的条目，再按原图地址去重。预览标号和确认写入共用同一顺序，
    /// 否则空提示词被剔除后，种子可能选到与绿色序号不一致的条目。
    fn page_indices(&self, prompts_only: bool) -> Vec<usize> {
        let mut seen = std::collections::HashSet::new();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, p)| p.eligible(&self.format, prompts_only))
            .filter_map(|(i, p)| seen.insert(p.original.as_str()).then_some(i))
            .collect()
    }

    fn run_picks(&self) -> Option<Vec<usize>> {
        let plan = self.run.as_ref()?;
        if !self.page_ready() {
            return None;
        }
        let index = self.page_indices(plan.prompts_only);
        if index.len() < plan.count {
            return None;
        }
        Some(
            super::draw::indices(plan.seed, plan.count, index.len())
                .into_iter()
                .map(|i| index[i])
                .collect(),
        )
    }

    /// 编辑器的两种已知布局都把 filter_data 紧接在 selection_data 后面。
    /// 没有主动修改时保留原始 JSON 字节，含无法识别的第三方格式。
    pub fn write_filter(&self, raw: &mut V) -> Result<bool> {
        if self.query.filter == self.original_filter {
            return Ok(false);
        }
        self.query.filter.write(raw)?;
        Ok(true)
    }

    /// 保存与搜索分开。必须先显式载入，避免把窗口默认值静默写入旧节点。
    pub fn save_query(&self, n: &mut V) -> Result<bool> {
        ensure!(self.loaded && self.conversion.is_none(), "请先载入节点条件");
        self.query.filter.search()?;
        let changed = Settings::write(n, &self.query, self.format.categories)?;
        Ok(self.write_filter(&mut n["widgets_values"][self.slot + 1])? || changed)
    }

    fn query_buttons(&mut self, ui: &mut egui::Ui, result: &mut Outcome) {
        let Some(saved) = &self.saved else { return };
        let s = match saved {
            Ok(s) => s,
            Err(e) => {
                ui.weak("无法载入节点条件").on_hover_text(e.to_string());
                return;
            }
        };
        let running = self.run.is_some();
        if ui
            .button(if running {
                "恢复原始条件"
            } else {
                "载入节点条件"
            })
            .on_hover_text(
                "恢复搜索词、站点、分级、筛选和提示词分类。清空待选，保留原列表，不发起搜索。",
            )
            .clicked()
        {
            // 取消仍在途的旧请求并释放纹理，防止旧页面配上新查询。
            self.hints.dismiss();
            self.request = None;
            self.active = None;
            self.items.clear();
            self.chosen.clear();
            self.edits = Default::default();
            self.textures.clear();
            self.failed = 0;
            self.page = 1;
            self.has_next = false;
            self.query = s.query.clone();
            // 临时运行没有保存格式偏好的字段，复原时回到刚打开本批次的状态。
            // 普通选图窗口则保留当前的下划线和括号偏好。
            if running {
                self.format = Format::default();
            }
            self.format.categories = s.categories;
            self.loaded = true;
            self.status = "已载入，请核对分级再搜索".into();
        }
        if !running
            && self.loaded
            && self.conversion.is_none()
            && (self.query != s.query || self.format.categories != s.categories)
            && ui
                .button("保存搜索条件")
                .on_hover_text("保存搜索词、站点、分级、筛选和分类，不改候选列表。")
                .clicked()
        {
            *result = Outcome::SaveQuery;
        }
    }

    /// 每次搜索只有一个接收端。通道最多积压四张已缩放图片，避免 UI 暂停时
    /// 堆积解码结果。发起网络请求和图片解码都在画布线程外执行。
    fn start(&mut self, ctx: &Context, page: u32) {
        self.hints.dismiss();
        self.request = None;
        self.items.clear();
        self.textures.clear();
        self.failed = 0;
        self.page = page;
        self.has_next = false;
        if self.active.as_ref() != Some(&self.query) {
            self.chosen.clear();
            self.edits = Default::default();
            self.active = Some(self.query.clone());
        }
        let query = self.query.clone();
        let base = self.base.clone();
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::sync_channel(4);
        let cancelled = Arc::new(AtomicBool::new(false));
        self.request = Some(Request {
            rx,
            cancelled: cancelled.clone(),
        });
        self.status = "正在读取图库…".into();
        std::thread::spawn(move || {
            let client = backend::http();
            let stop = || cancelled.load(Ordering::Relaxed);
            let send = |msg| {
                let sent = tx.send(msg).is_ok();
                ctx.request_repaint();
                sent
            };
            if let Ok((page, more)) = posts::search(&client, &base, &query, page, stop) {
                if !stop() && send(Message::Page(page.clone(), more)) {
                    for (i, p) in page.iter().enumerate() {
                        if stop() {
                            break;
                        }
                        let pixels = posts::thumbnail(&client, &base, p).ok();
                        if !send(Message::Thumb(i, pixels)) {
                            break;
                        }
                    }
                }
            } else {
                // 不把含有搜索词、站点地址或代理参数的网络异常写进状态栏。
                send(Message::Failure);
            }
            drop(tx);
            ctx.request_repaint();
        });
    }

    /// 本次点击授权先查询再提交。等待期间锁定查询选项，取消后丢弃接收端，
    /// 防止晚到的结果写入下一次运行。手动预览流程仍要求每一张缩略图可用。
    fn start_draw(&mut self, ctx: &Context) -> Result<()> {
        let plan = self.run.as_ref().context("需要先发起运行")?;
        // 搜索框可以粘贴长文本。执行前先按历史快照的写入规则检查，
        // 否则站点已经收到查询，候选却无法保存到本批工作流。
        super::settings::check_text(&self.query.text)?;
        self.query.filter.search()?;
        let prompts_only = plan.prompts_only;
        let (query, format) = (self.query.clone(), self.format.clone());
        let (base, ctx) = (self.base.clone(), ctx.clone());
        self.hints.dismiss();
        self.active = None;
        self.items.clear();
        self.textures.clear();
        self.failed = 0;
        let (tx, rx) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        self.request = Some(Request {
            rx,
            cancelled: cancelled.clone(),
        });
        self.automatic = Some(Automatic::Waiting);
        std::thread::spawn(move || {
            let stop = || cancelled.load(Ordering::Relaxed);
            let result =
                posts::candidates(&backend::http(), &base, &query, &format, prompts_only, stop);
            // 网络错误可能包含查询参数，状态栏不显示站点、地址和标签。
            let _ = tx.send(result.map_or(Message::Failure, Message::Candidates));
            ctx.request_repaint();
        });
        Ok(())
    }

    fn poll(&mut self, ctx: &Context) {
        let Some(job) = &self.request else { return };
        loop {
            match job.rx.try_recv() {
                Ok(Message::Candidates(data)) => {
                    let available = list(&data["selections"]).len();
                    if let Some(run) = &self.run
                        && available >= run.count
                    {
                        self.automatic = Some(Automatic::Ready(data));
                    } else {
                        self.automatic = None;
                        self.status =
                            format!("筛选后只剩 {available} 项，未提交。请调整条件或数量。");
                    }
                }
                Ok(Message::Page(page, more)) => {
                    self.has_next = more;
                    self.textures = vec![None; page.len()];
                    self.status = if page.is_empty() {
                        "本页没有可用图片".into()
                    } else {
                        format!("本页 {} 张", page.len())
                    };
                    self.items = page;
                }
                Ok(Message::Thumb(i, pixels)) => {
                    if let Some(pixels) = pixels {
                        self.textures[i] = Some(ctx.load_texture(
                            "board-thumbnail",
                            pixels,
                            egui::TextureOptions::LINEAR,
                        ));
                    } else {
                        self.failed += 1
                    }
                }
                Ok(Message::Failure) => {
                    self.automatic = None;
                    self.status = "查询失败，请检查插件、站点与网络后重试。".into()
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if matches!(self.automatic, Some(Automatic::Waiting)) {
                        self.automatic = None;
                        self.status = "抽取中断，未提交。".into();
                    }
                    self.request = None;
                    return;
                }
            }
        }
    }

    /// 追加保留原条目、手工编辑及未知字段。替换需单独点击，不能因打开
    /// 或关闭窗口而丢失原有选择。相同媒体只追加一次。
    pub fn apply(&self, raw: &mut V, replace: bool) -> Result<usize> {
        ensure!(!self.chosen.is_empty(), "请先选图");
        // 逐图编辑只作用于手动列表。整页抽取与运行仍从未修改的 items 取数据。
        self.write_items(
            raw,
            replace,
            self.chosen.values().map(|p| self.edits.post(p)),
        )
    }

    /// 整页替换只接受已结束且与当前搜索条件匹配的结果。不能把翻页前的多选
    /// 或未能预览的内容悄悄放进抽取范围。
    fn page_ready(&self) -> bool {
        self.page_draw
            && self.conversion.is_none()
            && self.request.is_none()
            && self.active.as_ref() == Some(&self.query)
            && !self.items.is_empty()
            && self.chosen.is_empty()
            && self.failed == 0
            && self.textures.iter().all(Option::is_some)
    }

    pub fn apply_page(&self, raw: &mut V) -> Result<usize> {
        if let Some(Automatic::Ready(data)) = &self.automatic {
            ensure!(self.run.is_some(), "抽取窗口已关闭");
            *raw = V::String(data.to_string());
            return Ok(list(&data["selections"]).len());
        }
        ensure!(self.page_ready(), "请先搜索并核对完整页面");
        if let Some(plan) = &self.run
            && plan.prompts_only
        {
            let rows = self.page_indices(true);
            ensure!(rows.len() >= plan.count, "有效提示词不足，请调整分类或数量");
            let entries: Vec<_> = rows
                .iter()
                .map(|&i| self.items[i].prompt_only(&self.format))
                .collect();
            *raw = V::String(serde_json::json!({"selections":entries}).to_string());
            return Ok(rows.len());
        }
        self.write_items(raw, true, self.items.iter())
    }

    fn write_items<'a>(
        &self,
        raw: &mut V,
        replace: bool,
        posts: impl Iterator<Item = &'a Post>,
    ) -> Result<usize> {
        let mut root = super::decode(raw)?;
        let entries = root["selections"].as_array_mut().context("无效选图列表")?;
        if replace {
            entries.clear()
        }
        let old = entries.len();
        for p in posts {
            let item = p.selection(&self.format);
            if !entries.iter().any(|e| e["image_url"] == item["image_url"]) {
                entries.push(item)
            }
        }
        let added = entries.len() - old;
        if added > 0 {
            *raw = V::String(root.to_string())
        }
        Ok(added)
    }

    /// 只供内置合成图使用。窗口启动前等待两张测试纹理，防止把空白界面误记为通过。
    pub(crate) fn fixture(&mut self, ctx: &Context) -> Result<()> {
        self.query.text = r"blue sky, tree \(leaf\)".into();
        self.start(ctx, 1);
        let start = std::time::Instant::now();
        while self.request.is_some() {
            ensure!(start.elapsed().as_secs() < 10, "图库合成图加载超时");
            self.poll(ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        ensure!(
            self.items.len() == 2
                && self.failed == 0
                && self
                    .textures
                    .iter()
                    .all(|t| t.as_ref().is_some_and(|t| t.resolution() == [64, 48])),
            "未收到预期的两张图库测试图片"
        );
        if self.run.is_none() {
            self.chosen
                .insert((1, 0, self.items[0].id.clone()), self.items[0].clone());
        }
        Ok(())
    }

    pub(crate) fn visible(&self, jobs: &[egui::ClippedPrimitive]) -> bool {
        self.textures.len()==2 && self.textures.iter().all(|t|t.as_ref().is_some_and(|t|{
            jobs.iter().any(|j| matches!(&j.primitive,egui::epaint::Primitive::Mesh(m)
                if m.texture_id==t.id()&&!m.indices.is_empty()&&j.clip_rect.intersects(m.calc_bounds())))
        }))
    }

    #[cfg(test)]
    pub(crate) fn hint_state(&self) -> (&str, usize, bool, bool, bool) {
        let (rows, busy, failed) = self.hints.state();
        (&self.query.text, rows, busy, failed, self.active.is_some())
    }
    /// 用原工作流做纯内存回读，不能将其中的查询或分级发送给测试服务。
    #[cfg(test)]
    pub fn verify_saved(&self, n: &V) -> Result<()> {
        let s = self
            .saved
            .as_ref()
            .and_then(|v| v.as_ref().ok())
            .context("无法读取图库搜索条件")?;
        let mut copy = n.clone();
        ensure!(
            !Settings::write(&mut copy, &s.query, s.categories)?
                && &copy == n
                && self.active.is_none()
                && self.request.is_none(),
            "搜索条件回读不一致"
        );
        Ok(())
    }
    #[cfg(test)]
    pub fn ready(&self) -> bool {
        self.request.is_none()
            && self.textures.len() == 2
            && self.textures.iter().all(Option::is_some)
    }
    /// 选项勾选后保持菜单打开，用户可组合筛选。全不选时也明确显示“全部”。
    fn rating_picker(&mut self, ui: &mut egui::Ui) {
        let count = self.query.ratings.iter().filter(|&&x| x).count();
        let labels = ["一般", "敏感", "限制", "成人"];
        let label = match count {
            0 | 4 => "全部分级".to_owned(),
            1 => labels[self.query.ratings.iter().position(|&v| v).unwrap()].to_owned(),
            _ => format!("{count} 种分级"),
        };
        egui::ComboBox::from_id_salt("rating")
            .width(86.)
            .selected_text(label)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                for (value, label) in self.query.ratings.iter_mut().zip(labels) {
                    ui.checkbox(value, label);
                }
                ui.weak("全不选也会搜索所有分级");
            });
    }

    /// 在模态框内显示写入错误，避免状态栏被遮挡后看不出失败原因。
    pub fn failed_write(&mut self, e: &anyhow::Error) {
        self.automatic = None;
        self.status = e.to_string();
    }

    pub fn show(&mut self, ctx: &Context) -> Outcome {
        self.poll(ctx);
        if self.viewer.show(ctx) || self.edits.show(ctx) {
            return Outcome::Pending;
        }
        let running = self.run.is_some();
        let mut result = Outcome::Pending;
        let modal = egui::Modal::new(egui::Id::unique("board-picker")).show(ctx, |ui| {
            let width = (ctx.content_rect().width() - 56.).clamp(280., 850.);
            ui.set_width(width);
            if let Some(mode) = &self.automatic {
                ui.heading("正在按条件抽取…");
                ui.spinner();
                if ui.button("取消运行").clicked() {
                    result = Outcome::Cancel;
                } else if matches!(mode, Automatic::Ready(_))
                    // egui 在释放鼠标时才产生 clicked。按下取消或遮罩的同一帧
                    // 收到候选时，先等指针释放，让取消事件优先于提交。
                    && !ui.input(|i| i.pointer.any_down())
                {
                    result = Outcome::RunPage;
                }
                return;
            }
            ui.horizontal_wrapped(|ui| {
                if let Some(plan)=&self.run {
                    ui.heading("本批次图库抽取");
                    if let Some((scope,ids))=&plan.scope{
                        ui.colored_label(C::LIGHT_BLUE,scope).on_hover_text(ids);
                    }
                    ui.weak(format!("节点 #{}  ·  {}/{}   每次 {} 张  ·  首轮种子 {}（{}）  ·  运行 {} 次{}",
                        plan.id,plan.number,plan.total,plan.count,plan.seed,plan.policy,plan.repeat,if plan.front {"（优先）"} else {""}));
                }else{
                    ui.heading("图库选图");
                    ui.weak("搜索经 ComfyUI 后端访问站点，选中后确认写入。");
                }
                self.hints.toggle(ui);
                self.query_buttons(ui,&mut result);
            });
            if self.run.is_some(){
                ui.colored_label(C::LIGHT_YELLOW,"搜索经后端访问站点。可先预览一页再确认，或按下方条件直接抽取。");
                ui.weak("候选与搜索设置仅进入本批次历史和输出元数据。原列表不变，排队成功后照常推进种子。");
            }
            if let Some(plan)=self.conversion {
                ui.colored_label(C::LIGHT_YELLOW,"转换后每次运行都使用固定列表。将移除随机参数和搜索设置，保留时间筛选。Ctrl+Z 可撤销。");
                if plan.resize {
                    ui.weak("原节点高度异常，确认时将按当前画布显示的 938 像素保存。");
                }
                if plan.saved>0 {
                    ui.horizontal_wrapped(|ui|{
                        ui.label(format!("原列表共 {} 项",plan.saved));
                        if ui.add_enabled(self.chosen.is_empty(),egui::Button::new("用原列表转为固定版")).clicked(){
                            result=Outcome::UseSaved;
                        }
                    });
                }
            }
            let mut go = None;
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("site")
                    .selected_text(self.query.source)
                    .show_ui(ui, |ui| {
                        for name in ["danbooru", "gelbooru"] {
                            ui.selectable_value(&mut self.query.source, name, name);
                        }
                    });
                self.rating_picker(ui);
                let enter=self.hints.input(ui,&mut self.query,&self.format,(width-320.).max(160.));
                if ui.button("搜索图片").clicked() || enter {
                    match self.query.filter.search() {
                        Ok((page, _)) => go = Some(page),
                        Err(e) => self.status = e.to_string(),
                    }
                }
            });
            let hint_height=self.hints.list(ui,&self.base,&mut self.query,&self.format);
            self.query.filter.controls(ui);
            ui.horizontal_wrapped(|ui| {
                ui.label("提示词").on_hover_text("不勾选任何分类时保留全部类别");
                for (flag, name) in self.format.categories.iter_mut().zip([
                    "画师",
                    "作品",
                    "角色",
                    "常规",
                    "元信息",
                ]) {
                    ui.checkbox(flag, name);
                }
                ui.separator();
                ui.checkbox(&mut self.format.spaces, "下划线转空格");
                ui.checkbox(&mut self.format.escape, "转义括号");
                if running && !self.format.categories.contains(&true){ui.weak("全部分类");}
            });
            ui.separator();
            let current = self.active.as_ref() == Some(&self.query);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(current && self.page > 1, egui::Button::new("上一页"))
                    .clicked()
                {
                    go = Some(self.page - 1)
                }
                ui.label(format!("第 {} 页", self.page));
                if ui
                    .add_enabled(
                        current && self.has_next && self.page < u32::MAX,
                        egui::Button::new("下一页"),
                    )
                    .clicked()
                {
                    go = Some(self.page + 1)
                }
                if self.request.is_some() {
                    ui.spinner();
                }
                ui.label(&self.status);
                if self.failed > 0 {
                    ui.colored_label(C::LIGHT_YELLOW, format!("{} 张预览失败", self.failed));
                }
                if self.active.is_some() && !current {
                    ui.weak("重新搜索会清空待选项");
                }
            });
            if let Some(page) = go {
                self.start(ctx, page);
            }
            let picks=self.run_picks();
            // 对应 bd310af9 的 multi_select_enabled。只记住本次界面会话的手动选择偏好，
            // 与工作流已有列表、随机数量及本轮自动抽取相互独立。
            let mode_id = egui::Id::unique("gallery-multi-select");
            let mut multi = !running && ui.data(|d| d.get_temp::<bool>(mode_id).unwrap_or(false));
            let height = ((ctx.content_rect().height() - if running {450.}else{350.}).clamp(100., if running {320.}else{435.})-hint_height).max(36.);
            let cols = ((width - 12.) / 145.).floor().max(1.) as usize;
            let w = (width - 14. - (cols - 1) as f32 * ui.spacing().item_spacing.x) / cols as f32;
            egui::ScrollArea::vertical()
                .id_salt(("posts", self.page))
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (row, chunk) in self.items.chunks(cols).enumerate() {
                        ui.horizontal(|ui| {
                            for (col, p) in chunk.iter().enumerate() {
                                let i = row * cols + col;
                                let selected = self
                                    .chosen
                                    .iter()
                                    .find(|(_, a)| a.id == p.id)
                                    .map(|(k, _)| k.clone());
                                let (rect, response) =
                                    ui.allocate_exact_size(vec2(w, 154.), egui::Sense::click());
                                let chosen=picks.as_ref().and_then(|order|order.iter().position(|&at|at==i));
                                let bg = if chosen.is_some() {C::from_rgb(29,113,83)} else if selected.is_some() {
                                    C::from_rgb(12, 96, 132)
                                } else if response.hovered() {
                                    C::from_rgb(54, 60, 72)
                                } else {
                                    C::from_rgb(36, 39, 46)
                                };
                                ui.painter().rect_filled(rect, 6, bg);
                                let area = egui::Rect::from_min_size(
                                    rect.min + vec2(5., 5.),
                                    vec2(w - 10., 119.),
                                );
                                if let Some(t) = &self.textures[i] {
                                    let size = t.resolution_vec2();
                                    let scale = (area.width() / size.x).min(area.height() / size.y);
                                    ui.painter().image(
                                        t.id(),
                                        egui::Rect::from_center_size(area.center(), size * scale),
                                        egui::Rect::from_min_max(
                                            egui::Pos2::ZERO,
                                            egui::pos2(1., 1.),
                                        ),
                                        C::WHITE,
                                    );
                                } else {
                                    ui.painter().text(
                                        area.center(),
                                        egui::Align2::CENTER_CENTER,
                                        "暂无预览",
                                        egui::FontId::proportional(13.),
                                        C::GRAY,
                                    );
                                }
                                ui.painter().text(
                                    rect.center_bottom() - vec2(0., 16.),
                                    egui::Align2::CENTER_CENTER,
                                    if let Some(order)=chosen {format!("首轮 {}  ·  #{}",order+1,p.id)} else {
                                        format!("{}#{}",if selected.is_some() { "已选  " } else { "" },p.id)
                                    },
                                    egui::FontId::proportional(14.),
                                    C::WHITE,
                                );
                                let edit = !running && self.edits.button(ui, area, p, &self.format, &response);
                                // 只允许手动网格主动取原图；纯提示词运行预览仍然不下载原图。
                                let view = !running && self.viewer.button(ui, area, &self.base, p);
                                if response
                                    .on_hover_ui(|ui| {
                                        ui.set_max_width(370.);
                                        let post = if running { p } else { self.edits.post(p) };
                                        ui.label(text(&post.selection(&self.format)["prompt"]));
                                    })
                                    .clicked() && !running && !edit && !view
                                {
                                    // 原版先记录本图是否选中，再清除其他图并反转本图。
                                    // 切换模式本身不丢弃跨页草稿，单选在下一次点图时生效。
                                    if !multi {
                                        self.chosen.clear();
                                    }
                                    if let Some(k) = selected {
                                        self.chosen.remove(&k);
                                    } else {
                                        // 刷新后新帖子可能占用原有位置，ID 也是键的一部分。
                                        self.chosen.insert((self.page, i, p.id.clone()), p.clone());
                                    }
                                }
                            }
                        });
                    }
                });
            ui.separator();
            if let Some(plan)=&self.run {
                if let Some(first)=picks.as_ref().and_then(|v|v.first()){
                    let prompt=self.items[*first].selection(&self.format);
                    ui.add(egui::Label::new(format!("首张提示词   {}",text(&prompt["prompt"]))).truncate());
                } else if self.page_ready() {
                    ui.colored_label(C::LIGHT_RED,"去重后候选不足，请换页或调整搜索条件。");
                } else {
                    ui.weak("完整加载后将标出首轮结果。更改搜索条件后需重新搜索。");
                }
                let direct = if plan.number == plan.total {"按条件抽取并运行"} else {"按条件抽取，继续下一节点"};
                let note = if plan.prompts_only {"两种运行方式均仅提交提示词，不下载原图。手动搜索会加载缩略图。"} else {"按整图接线判断，两种运行方式均会下载抽中的原图，即使只运行部分分支。"};
                let mut start = false;
                ui.horizontal_wrapped(|ui|{
                    start = ui.add_enabled(self.request.is_none(),egui::Button::new(direct)).clicked();
                    if self.query.unrestricted_tags_and_rating() {
                        ui.colored_label(C::LIGHT_YELLOW,"未限定标签和分级，联网取最多 3 页，不预览。");
                    } else {
                        ui.weak("联网取最多 3 页，本批按种子抽取，不预览。");
                    }
                });
                ui.horizontal_wrapped(|ui|{
                    let action=if plan.number==plan.total {"确认抽取并运行"}else{"确认本页，继续下一节点"};
                    if ui.add_enabled(picks.is_some(),egui::Button::new(action).fill(C::from_rgb(40,90,178))).clicked(){
                        result=Outcome::RunPage;
                    }
                    if self.prompt_copy && ui.button("核对上次文字…")
                        .on_hover_text("放弃本次抽取，查看使用上次显示文字的固定副本").clicked(){
                        result=Outcome::ReviewPrompt;
                    }
                    if ui.button("取消运行").clicked(){result=Outcome::Cancel;}
                    ui.weak(note);
                });
                if start && let Err(e) = self.start_draw(ctx) {
                    self.status = e.to_string();
                }
                return;
            }
            let summary = if let Some(first) = self.chosen.values().next() {
                format!(
                    "首张提示词   {}",
                    text(&self.edits.post(first).selection(&self.format)["prompt"])
                )
            } else if multi {
                "点击图片可多选，按页码与画面顺序写入。".to_owned()
            } else {
                "单选模式，点击图片可换选，再点已选图可清除选择。".to_owned()
            };
            ui.add(egui::Label::new(summary).truncate());
            ui.horizontal_wrapped(|ui| {
                if ui.checkbox(&mut multi, "多选")
                    .on_hover_text("关闭后下次点图会清除其他待选项，已保存的列表不受影响。")
                    .changed() {
                    ui.data_mut(|d| d.insert_temp(mode_id, multi));
                }
                ui.strong(format!("已选择 {} 张", self.chosen.len()));
                if ui.button("清空待选").clicked() {
                    self.chosen.clear()
                }
                ui.separator();
                let enabled = !self.chosen.is_empty();
                let (append,replace)=match self.conversion{
                    Some(p) if p.saved==0=>("确认转为固定版",None),
                    Some(_)=>("追加并转为固定版",Some("替换并转为固定版")),
                    None=>("追加到列表",Some("替换原列表")),
                };
                if ui
                    .add_enabled(enabled, egui::Button::new(append))
                    .clicked()
                {
                    result = Outcome::Apply(false)
                }
                if let Some(label)=replace && ui
                    .add_enabled(enabled, egui::Button::new(label))
                    .clicked()
                {
                    result = Outcome::Apply(true)
                }
                if self.original_filter != self.query.filter && ui.button("仅保存筛选").clicked() {
                    result = Outcome::SaveFilter;
                }
                if self.page_draw && self.conversion.is_none()
                    && ui.add_enabled(self.page_ready(),egui::Button::new("用本页替换抽取候选"))
                        .on_hover_text("按图片地址去重，替换全部候选并启用列表抽取。保留原搜索条件，Ctrl+Z 可撤销。")
                        .on_disabled_hover_text("先完成搜索和预览，清空待选并保持搜索条件不变。").clicked(){
                    result=Outcome::DrawPage;
                }
                if ui.button("取消").clicked() {
                    result = Outcome::Cancel
                }
            });
        });
        // 无效的日期不能清空旧列表或关闭草稿，让用户直接修改输入。
        if matches!(
            result,
            Outcome::SaveFilter | Outcome::Apply(_) | Outcome::UseSaved
        ) && self.query.filter != self.original_filter
            && let Err(e) = self.query.filter.search()
        {
            self.status = e.to_string();
            return Outcome::Pending;
        }
        if modal.should_close() {
            Outcome::Cancel
        } else {
            result
        }
    }
}

#[test]
fn gallery_manual_first_eligible_duplicate() {
    let mut picker = Picker::new("", 0, &serde_json::json!({"widgets_values":["{}", "{}"]}));
    let first = Post::tag_fixture().retag(&Default::default());
    let mut second = Post::tag_fixture();
    second.id = "13".into();
    picker.items = vec![first, second];
    assert_eq!(picker.page_indices(true), [1]);
    assert_eq!(picker.page_indices(false), [0]);
}
