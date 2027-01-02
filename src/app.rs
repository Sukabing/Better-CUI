//! 统一处理工具栏、键盘、画布和后台事件。网络线程只发送数据，所有文档
//! 修改和纹理生命周期均留在 UI 线程；运行中的任务绑定提交时的文档。
use crate::{
    backend::{self, Event},
    canvas::{Action, BLUE, Canvas},
    extensions,
    graph::*,
    jobs, mask, models, prompt,
};
use anyhow::{Context as _, Result, ensure};
use egui::{Align, Button, Color32 as C, Key, Layout, Panel, Pos2, RichText, Ui, vec2};
use serde_json::{Value as V, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    time::Duration,
};

mod api_export;
mod assets;
mod board_dialog;
mod box_editor;
mod branch_check;
mod catalog;
#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
mod choice_tests;
mod choices;
#[cfg(test)]
mod color_tests;
#[cfg(test)]
mod completion_tests;
mod delete_nodes;
mod delivery;
mod embedded_probe;
mod execution;
mod fit;
#[cfg(test)]
mod fit_tests;
#[cfg(test)]
mod group_clipboard_tests;
#[cfg(test)]
mod group_motion_tests;
mod inline;
mod instances;
#[cfg(test)]
mod job_gallery_tests;
#[cfg(test)]
mod layout_tests;
mod library;
#[cfg(test)]
mod link_tests;
mod middle_defaults;
#[cfg(test)]
mod middle_port_tests;
#[cfg(test)]
mod mixed_selection_tests;
mod mux;
#[cfg(test)]
mod navigation_tests;
#[cfg(test)]
mod number_tests;
#[cfg(test)]
mod original_tests;
#[cfg(test)]
mod output_tests;
mod outputs;
mod params;
mod partial;
mod path_check;
mod picker;
#[cfg(test)]
mod primitive_tests;
#[cfg(test)]
mod proxy_tests;
pub(crate) mod recovery;
#[cfg(test)]
mod recovery_live;
#[cfg(test)]
mod release_tests;
mod relink_probe;
pub(crate) mod reuse;
mod reuse_probe;
#[cfg(test)]
mod rg_route_tests;
mod sections;
pub(crate) mod segments;
mod settings;
mod shortcut_panel;
use shortcut_panel::ActionId;
mod show_cache;
mod states;
mod story;
mod structured;
mod tabs;
mod timeline_recovery;
mod timing;
mod upgrades;
mod video_editor;
mod weight;
#[cfg(all(test, feature = "metrics"))]
mod zoom_tests;

fn empty_workflow() -> V {
    json!({"version":0.4,"last_node_id":0,"last_link_id":0,"nodes":[],"links":[],"groups":[],"config":{},"extra":{}})
}

pub struct App {
    tabs: tabs::Tabs,
    director: Option<crate::director::Editor>,
    story: Option<story::Editor>,
    boxes: Option<box_editor::Editor>,
    video_editor: Option<video_editor::Editor>,
    timing: Option<timing::Editor>,
    pub expect_timing: bool,
    inline: Option<inline::Session>,
    pub(crate) text_probe: Option<usize>,
    pub(crate) relink_probe: Option<relink_probe::Replay>,
    pub doc: V,
    pub path: Option<PathBuf>,
    pub base: String,
    pub status: String,
    pub(crate) alerts: crate::notification::Alerts,
    saved: V,
    geometry: Option<crate::canvas::Geometry>,
    dirty: Option<bool>,
    submitting: Option<jobs::Batch>,
    pub jobs: jobs::Drawer,
    assets: Option<assets::Shelf>,
    models: models::Library,
    completion: models::completion::Completion,
    library: library::Library,
    remote: Option<library::Remote>,
    pub(crate) library_probe: bool,
    pub(crate) model_probe: bool,
    video_tail: Option<egui::ColorImage>,
    port_probe: bool,
    // 联动只在本次连接中生效。保存节点 ID，避免排队期间删除其他节点造成下标漂移。
    auto_triggers: bool,
    pending_triggers: Vec<V>,
    repeats: usize,
    runs: BTreeMap<u64, String>,
    // 与 runs 同属窗口，按提交序号定位，切换标签不会丢失后台任务的范围。
    branches: BTreeMap<u64, std::collections::BTreeSet<String>>,
    serial: u64,
    problems: execution::Problems,
    visible: u64,
    // 换文档后旧任务仍可取消，但不能再取得预览权。时间来自同一后端，
    // 与本地系统时钟无关；旧服务不提供时仍按提交编号隔离迟到的消息。
    first_visible: u64,
    visible_start: u64,
    last_output: u64,
    // 仅 --queue-probe 启用，在创建计量器后的首帧提交内置图。
    queue_probe: Option<usize>,
    // 快捷键、截图和测试主动等待都会接收事件。仅在测试版的共同入口记下
    // 开始时间，避免把正常重绘已处理的消息误报为丢失。
    #[cfg(test)]
    test_run_starts: Vec<(u64, u64)>,
    branch_probe: bool,
    pub(crate) inference: Option<crate::probe::inference::Inference>,
    reuse_probe: Option<reuse_probe::Replay>,
    // 仅 --preview-at 与 --probe 合用时记录可见网格。每次窗口成功结束还需通过显存采样。
    pub(crate) preview_probe: Option<(String, usize)>,
    pub expect_inline: bool,
    embedded_probe: Option<embedded_probe::Replay>,
    // 只对显式离线属性回放计数，必须经过有实际选区的属性面板。
    pub(crate) inspect_paints: Option<usize>,
    pub(crate) expect_api: bool,
    pub(crate) expect_branches: bool,
    pub(crate) expect_paths: bool,
    pub(crate) pixel_frames: Option<(usize, usize)>,
    undo: Vec<V>,
    redo: Vec<V>,
    sub: Option<usize>,
    // 每次进入记录父图 UUID、实例 ID 与视口，跨撤销后按 ID 恢复，避免下标漂移。
    parents: Vec<(Option<String>, V, Canvas)>,
    canvas: Canvas,
    pub(crate) minimap: crate::canvas::minimap::Minimap,
    shortcut_panel: shortcut_panel::Shortcuts,
    preferences: settings::Preferences,
    inspector: bool,
    param_filter: params::Filter,
    sections: sections::Sections,
    widget: Option<(usize, usize, Pos2)>,
    choice_list: choices::List,
    group_edit: Option<(usize, String)>,
    server_edit: Option<String>,
    // 快照仅保存上次地址供连接对话框回填。实际请求地址置空，缩略图也停用。
    reconnect: Option<String>,
    api_dialog: Option<api_export::Dialog>,
    preview_choices: Option<outputs::Dialog>,
    mux: Option<mux::Dialog>,
    recovery: Option<recovery::Dialog>,
    segments: Option<segments::Dialog>,
    branch_check: Option<branch_check::Dialog>,
    path_check: Option<path_check::Dialog>,
    board_probe: Option<usize>,
    board_dialog: Option<board_dialog::BoardDialog>,
    upgrade_rules: Option<upgrades::Dialog>,
    search: Option<picker::Picker>,
    search_placement: Option<picker::Placement>,
    node_library: picker::shelf::Shelf,
    search_weights: backend::SearchWeights,
    weight_request: u64,
    picker_probe: bool,
    finder: Option<crate::finder::Finder>,
    report: Option<crate::compat::Report>,
    ports: Option<crate::subgraph::port_editor::Editor>,

    catalog: V,
    gallery: crate::gallery::Gallery,
    inputs: crate::upload::InputPreviews,
    pub mask: Option<Box<mask::Editor>>,
    tx: delivery::Delivery,
    rx: Receiver<Event>,
    busy: bool,

    active: String,
    progress: f32,
    overall: Option<crate::backend::overall::Snapshot>,
}
impl App {
    pub fn new(doc: V, path: Option<PathBuf>, base: String) -> Self {
        let (tx, rx) = mpsc::sync_channel(4);
        let (doc, status) =
            crate::subgraph::proxy::prepare(doc, &V::Null, "双击空白添加节点，双击节点编辑参数");
        Self {
            tabs: Default::default(),
            saved: doc.clone(),
            alerts: Default::default(),
            geometry: None,
            dirty: Some(false),
            submitting: None,
            doc,
            path,
            base,
            status,
            undo: vec![],
            redo: vec![],
            sub: None,
            parents: vec![],
            canvas: Canvas::default(),
            minimap: Default::default(),
            shortcut_panel: Default::default(),
            preferences: Default::default(),
            inspector: false,
            param_filter: Default::default(),
            sections: Default::default(),
            widget: None,
            choice_list: Default::default(),
            director: None,
            story: None,
            boxes: None,
            video_editor: None,
            timing: None,
            expect_timing: false,
            inline: None,
            text_probe: None,
            relink_probe: None,
            group_edit: None,
            server_edit: None,
            reconnect: None,
            api_dialog: None,
            preview_choices: None,
            mux: None,
            recovery: None,
            segments: None,
            branch_check: None,
            path_check: None,
            board_probe: None,
            board_dialog: None,
            upgrade_rules: None,
            search: None,
            search_placement: None,
            node_library: Default::default(),
            search_weights: Default::default(),
            weight_request: 0,
            finder: None,
            report: None,
            ports: None,
            picker_probe: false,
            catalog: V::Null,
            gallery: Default::default(),
            inputs: Default::default(),
            mask: None,
            tx: delivery::Delivery::new(tx),
            rx,
            busy: false,
            jobs: Default::default(),
            assets: None,
            models: Default::default(),
            completion: Default::default(),
            library: Default::default(),
            remote: None,
            library_probe: false,
            model_probe: false,
            video_tail: None,
            port_probe: false,
            auto_triggers: false,
            pending_triggers: vec![],
            repeats: 1,
            runs: Default::default(),
            branches: Default::default(),
            serial: 0,
            problems: Default::default(),
            visible: 0,
            first_visible: 0,
            visible_start: 0,
            last_output: 0,
            queue_probe: None,
            #[cfg(test)]
            test_run_starts: Vec::new(),
            branch_probe: false,
            inference: None,
            reuse_probe: None,
            preview_probe: None,
            expect_inline: false,
            embedded_probe: None,
            inspect_paints: None,
            expect_api: false,
            expect_branches: false,
            expect_paths: false,
            pixel_frames: None,
            active: String::new(),
            progress: 0.,
            overall: None,
        }
    }
    /// 当前实际显示的画布。巡检也通过此处取图，避免把请求的子图当作已显示的子图。
    pub(crate) fn g(&self) -> &V {
        graph(&self.doc, self.sub)
    }
    /// 连续拖动的每一步都要作废布局，不能只依赖拖动开始时的撤销点。
    /// dirty 只服务标题栏，关闭前仍比较完整文档，避免缓存影响未保存提示。
    fn invalidate(&mut self) {
        self.node_library.cancel();
        self.sections.invalidate();
        self.canvas.wires = None;
        self.api_dialog = None;
        self.preview_choices = None;
        self.recovery = None;
        self.segments = None;
        self.branch_check = None;
        self.path_check = None;
        // 搜索持有节点与分线下标，编辑图后必须重新定位源头。
        self.search = None;
        self.search_placement = None;
        self.report = None;
        self.geometry = None;
        self.dirty = None;
        self.ports = None;
        self.finder = None;
    }
    fn edit(&mut self) -> &mut V {
        self.invalidate();
        graph_mut(&mut self.doc, self.sub)
    }
    fn current_id(&self) -> Option<String> {
        self.sub.map(|_| key(&self.g()["id"]))
    }
    fn locate(&self, id: &str) -> Option<usize> {
        subgraphs(&self.doc)
            .iter()
            .position(|d| key(&d["id"]) == id)
    }
    fn back(&mut self) {
        self.node_library.cancel();
        self.pending_triggers.clear();
        while let Some((parent, id, mut canvas)) = self.parents.pop() {
            let sub = parent.as_deref().and_then(|name| self.locate(name));
            if parent.is_some() && sub.is_none() {
                continue;
            }
            canvas.cancel_drag();
            self.sub = sub;
            self.geometry = None;
            if let Some(i) = list(&self.g()["nodes"]).iter().position(|n| n["id"] == id) {
                canvas.selected.push(i);
            }
            self.canvas = canvas;
            self.widget = None;
            self.group_edit = None;
            self.search = None;
            self.search_placement = None;
            return;
        }
        self.navigate(None);
    }
    /// 历史快照可以删除子图，也可能仅改变其下标。找不到当前图时退一层。
    fn restore_scope(&mut self, scope: Option<String>) {
        self.pending_triggers.clear();
        self.canvas.cancel_drag();
        self.widget = None;
        self.group_edit = None;
        if let Some(id) = scope {
            self.sub = self.locate(&id);
            if self.sub.is_none() {
                self.back();
            }
        }
    }
    pub fn navigate(&mut self, sub: Option<usize>) {
        self.node_library.cancel();
        self.pending_triggers.clear();
        self.parents.clear();
        self.ports = None;
        self.finder = None;
        self.widget = None;
        self.group_edit = None;
        self.sub = sub;
        self.geometry = None;
        self.canvas = Canvas::default();
        // 直接按定义导航时不绑定任何实例。底栏选择具体路径会逐层进入。
        if sub.is_some() {
            self.canvas.prefix = None;
        }
        self.search = None;
        self.search_placement = None;
    }
    pub fn open_viewer(&mut self) -> Result<()> {
        self.node_library.cancel();
        ensure!(
            !self.gallery.nodes.is_empty(),
            "查看器需要 --smoke、--batch-smoke 或 --preview"
        );
        self.gallery.latest();
        Ok(())
    }
    pub fn actual_pixels(&mut self, probe: bool) -> Result<()> {
        self.gallery.prepare_pixels()?;
        self.pixel_frames = probe.then_some((0, 0));
        Ok(())
    }
    pub fn attach_director(
        &mut self,
        ctx: &egui::Context,
        path: &[PathBuf],
        probe: bool,
    ) -> Result<()> {
        self.director
            .as_mut()
            .context("请先打开分段导演台")?
            .attach_reel(ctx, path, probe)
    }
    pub fn prepare_director_shots(&mut self, snapshot: bool) -> Result<()> {
        self.director
            .as_mut()
            .context("请先打开分段导演台")?
            .prepare_shots(snapshot)
    }
    pub fn open_director(&mut self) -> Result<()> {
        let i = list(&self.g()["nodes"])
            .iter()
            .position(crate::director::known)
            .context("未找到分段导演台")?;
        self.action(Action::Director(i, None))
    }
    /// 截图与后台显存回放用同一张首尾帧预览，避免截到加载占位。
    pub fn preload_director(&mut self, ctx: &egui::Context) {
        if let Some(e) = self.director.as_mut()
            && self.catalog[crate::director::CLASS].is_object()
        {
            e.poll_pictures(ctx, Some(&self.base), &self.catalog, true);
        }
    }
    pub(crate) fn history_sample() -> Result<Self> {
        let mut app = Self::new(parse(crate::SAMPLE)?, None, String::new());
        app.jobs.history_sample();
        Ok(app)
    }

    pub fn enable_queue_probe(&mut self) {
        self.jobs.open = true;
        self.queue_probe = Some(0);
    }
    #[cfg(all(windows, feature = "metrics"))]
    pub fn video_child(&mut self) -> Result<Option<(crate::metrics::Decoder<'_>, bool)>> {
        match &mut self.gallery.player {
            Some(p) => p.video_child(),
            None => Ok(None),
        }
    }
    /// 即使显存计数为零，网络中断、任务未完成或预览缺失的测试也不算通过。
    pub fn open_ports(&mut self, probe: bool) -> Result<()> {
        self.port_probe = probe;
        self.action(Action::Ports(!list(&self.g()["inputs"]).is_empty(), 0))
    }
    /// 隐藏视频测量固定只向样例的 #6 注入一份本地素材，不更改用户的循环偏好。
    pub(crate) fn measure_full_video(&mut self) -> Result<()> {
        let source = self
            .gallery
            .nodes
            .get("6")
            .and_then(|b| b.first())
            .and_then(|f| f.original.clone())
            .context("缺少本地视频")?;
        let (player, tail) = crate::media::Player::measure_once(source)?;
        self.gallery.player = Some(player);
        self.video_tail = Some(tail);
        Ok(())
    }
    /// 着色器和算子首次加载可能超过普通固定时长，推理测试留出冷启动时间。
    pub(crate) fn sample_deadline(&self) -> Option<f32> {
        if self.video_tail.is_some() {
            return Some(
                self.gallery
                    .player
                    .as_ref()
                    .map_or(0., crate::media::Player::playback_deadline),
            );
        }
        let run = self.inference.as_ref()?;
        if let Some(probe) = &self.reuse_probe {
            return Some(if probe.done() { 0. } else { run.deadline() });
        }
        (self.serial == 0 || self.working() || run.pending_frame()).then(|| run.deadline())
    }
    pub(crate) fn inspect_meshes(&mut self, jobs: &[egui::ClippedPrimitive]) {
        if let Some(run) = &mut self.inference {
            run.meshes(jobs, &self.gallery);
            #[cfg(all(windows, feature = "metrics"))]
            run.source_badges(&self.canvas.source_badges);
        }
        if let Some(count) = &mut self.board_probe
            && self
                .board_dialog
                .as_ref()
                .is_some_and(|d| d.picker.visible(jobs))
        {
            *count += 1;
        }
        if let Some((id,count))=&mut self.preview_probe
            && let Some(frame)=self.gallery.nodes.get(id).and_then(|v|v.first())
            && jobs.iter().any(|j|matches!(&j.primitive,egui::epaint::Primitive::Mesh(m)
                if m.texture_id==frame.thumb.id() && !m.indices.is_empty() && j.clip_rect.intersects(m.calc_bounds()))){
            *count+=1;
        }
    }
    pub fn verify_probe(&self) -> Result<()> {
        self.jobs.verify_history_sample()?;
        if let Some(viewer) = &self.jobs.viewer {
            viewer.verify()?;
        }
        self.verify_embedded_or_tabs()?;
        self.verify_library()?;
        if let Some((valid, total)) = self.pixel_frames {
            println!("actual_size_frames={valid} total={total}");
            ensure!(total > 0 && valid == total, "实际像素查看未对齐");
        }
        if self.expect_timing {
            let timing = self.timing.as_ref().context("时段编辑器已关闭")?;
            ensure!(
                timing.frames > 0 && self.doc == self.saved,
                "时段未绘制或用户文档变化"
            );
            println!("timing_frames={} unchanged=true", timing.frames);
        }
        if let Some(editor) = &self.video_editor {
            editor.verify(self)?;
        }
        if let Some(editor) = &self.boxes {
            ensure!(
                editor.frames > 0
                    && (editor.source_demo || self.doc == self.saved)
                    && self.serial == 0
                    && self.g()["nodes"][editor.idx] == editor.original,
                "边界框编辑页未绘制或已修改原件"
            );
            println!(
                "box_editor frames={} unchanged=true submitted={}",
                editor.frames,
                u8::from(editor.source_demo)
            );
        }
        if let Some(editor) = &self.story {
            ensure!(editor.frames > 0, "分镜页面没有绘制");
            println!("storyboard_frames={}", editor.frames);
        }
        if let Some(editor) = &self.director {
            editor.verify_reel()?;
        }
        self.verify_preview_choices()?;
        if self.expect_branches {
            ensure!(self.branch_check.is_some(), "输出检查已关闭");
        }
        self.verify_branch_check()?;
        self.verify_model_paths()?;
        if self.expect_api {
            self.verify_api_preview()?;
        }
        if let Some(count) = self.inspect_paints {
            ensure!(
                count > 0
                    && self.inspector
                    && self.reconnect.is_some()
                    && self.doc == self.saved
                    && self.serial == 0,
                "离线属性面板未绘制或文档状态已变化"
            );
            println!("offline_inspector paints={count} unchanged=true submitted=0");
            if let Some(hits) = self.completion.previewed {
                let painted = self.completion.paints();
                ensure!(
                    hits > 0 && self.completion.visible() && painted > 0 && painted + 2 >= count,
                    "LoRA 候选未持续显示，绘制 {painted}/{count}"
                );
                println!("lora_suggestions={hits} suggestion_paints={painted}");
            }
            if self.sections.favorites {
                println!("favorite_parameters={}", self.sections.groups);
            } else if self.sections.all {
                println!("parameter_groups={}", self.sections.groups);
            }
            if self.param_filter.open {
                println!("filtered_parameters={}", self.param_filter.shown);
            }
        }
        if let Some(count) = self.board_probe {
            ensure!(count > 0, "图库的两张缩略图未同时显示");
            println!("board_search visible_pair_frames={count}");
        }
        if let Some((id, count)) = &self.preview_probe {
            ensure!(*count > 0, "指定预览没有出现在可见区域");
            println!(
                "exposed_probe depth={} visible_mesh_frames={count}",
                id.matches(':').count()
            );
        }
        if let Some(dialog) = &self.upgrade_rules {
            // 回放日志只保留数量，避免将真实工作流里的节点名和参数带进报告。
            ensure!(dialog.error.is_empty(), "升级检查窗口出错");
            println!(
                "upgrade_dialog candidates={}",
                crate::migrate::candidates(&self.doc, &self.catalog, &dialog.rules).len()
            );
        }
        if self.branch_probe {
            self.verify_branches()?;
        }
        if let Some(probe) = &self.reuse_probe {
            ensure!(probe.done(), "原图回传超时 · {}", self.status);
        } else if let Some(run) = &self.inference {
            run.verify(&self.gallery, &self.status)?;
        }
        if self.text_probe.is_some() {
            self.verify_text_probe()?;
        }
        if self.relink_probe.is_some() {
            self.verify_relink_probe()?;
        }
        if self.picker_probe {
            self.verify_picker()?;
        }
        if self.port_probe {
            ensure!(self.ports.is_some(), "端口面板已提前关闭");
            println!(
                "port_editor inputs={} outputs={}",
                list(&self.g()["inputs"]).len(),
                list(&self.g()["outputs"]).len()
            );
        }
        if self.model_probe {
            let count = self.models.preview_count();
            ensure!(self.models.open && count > 0, "模型库未显示任何缩略图");
            println!(
                "model_entries={} previews={count}",
                self.models.entries.len()
            );
        }
        if self.expect_inline || self.gallery.hover_frames > 0 {
            println!("inline_video_frames={}", self.gallery.hover_frames);
            ensure!(self.gallery.hover_frames > 1, "画布视频预览没有连续播放");
        }
        if let Some(tail) = &self.video_tail {
            self.gallery
                .player
                .as_ref()
                .context("视频播放器提前关闭")?
                .verify_tail(tail)?;
        }
        if let Some(player) = &self.gallery.player {
            player.verify()?;
        }
        if let Some(editor) = &self.mask {
            editor.verify()?;
        }
        if let Some(completed) = self.queue_probe {
            let frames = self
                .gallery
                .nodes
                .get("6")
                .ok_or_else(|| anyhow::anyhow!("未显示四图预览"))?;
            ensure!(
                !self.working()
                    && self.serial == 3
                    && completed == 3
                    && self.last_output == 3
                    && frames.len() == 4
                    && frames.iter().all(|f| f.thumb.resolution() == [768, 512]),
                "队列复测未完成 · {completed}/3 · {}",
                self.status
            );
            let count = self.jobs.thumbnail_count();
            ensure!(count > 0 && self.jobs.open, "任务面板未显示历史缩略图");
            println!(
                "queue_completed={completed} latest_images={} history_thumbnails={count}",
                frames.len()
            );
        }
        Ok(())
    }
    pub fn animate(&mut self, s: f32) {
        if let Some(editor) = &mut self.boxes {
            editor.animate(s);
            return;
        }
        if let Some(editor) = &mut self.story {
            editor.animate();
            return;
        }
        self.embedded_animate(s);
        self.animate_library(s);
        if self.branch_probe
            && let Err(e) = self.next_branch()
        {
            self.status = e.to_string();
        }
        if let Some(mask) = &mut self.mask {
            mask.blit = None;
            mask.animate(s);
            return;
        }
        // 成图提交后停住相机，用真实查看器和新建的分支测量，避免动画移动目标像素。
        if self.reuse_probe.as_ref().is_some_and(|p| !p.generating()) {
            self.canvas.probe = None;
            return;
        }
        if self.inference.is_some() && self.serial == 0 {
            self.start(true);
        }
        if self.queue_probe.is_some() && self.serial == 0 {
            self.repeats = 3;
            self.start(true);
        }
        if let Some(viewer) = &mut self.jobs.viewer {
            viewer.animate(s);
            return;
        }
        if self.gallery.opened {
            self.gallery.animate(s);
        }
        if self.picker_probe {
            self.scroll_picker(s);
        }
        if self.text_probe.is_none() && self.relink_probe.is_none() {
            // 配对图库自动排版把成图放在最右上角。提交时刻随模型加载而变，
            // 使用完整取景，避免平移缩放恰好把应校验的成图裁出窗口。
            self.canvas.probe = Some(self.inference.as_ref().map_or(s, |run| run.camera_time(s)));
        }
    }
    fn checkpoint(&mut self) {
        // 其他操作产生独立历史项时，不能将之后的文本输入并入前一次编辑。
        if let Some(session) = &mut self.inline {
            session.grouped = false;
        }
        self.invalidate();
        if self.undo.last() != Some(&self.doc) {
            if self.undo.len() >= 48 {
                self.undo.remove(0);
            }
            self.undo.push(self.doc.clone());
        }
        self.redo.clear();
    }
    fn history(&mut self, redo: bool) {
        let scope = self.current_id();
        let (src, dst) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(doc) = src.pop() {
            // 历史保存整张图，删除或重新排序可改变任意数组下标。先记录
            // 原选区顺序，再按当前作用域内的 ID 和类型找回仍存在的节点。
            // 拖动、弹窗和分线点使用旧几何，仍由 restore_scope 全部重置。
            let old = list(&graph(&self.doc, self.sub)["nodes"]);
            let selection: Vec<_> = self
                .canvas
                .selected
                .iter()
                .filter_map(|&i| {
                    let n = old.get(i)?;
                    Some((n.get("id")?.to_string(), n["type"].clone()))
                })
                .collect();
            dst.push(std::mem::replace(&mut self.doc, doc));
            self.invalidate();
            self.restore_scope(scope.clone());
            self.check_instance();
            if !selection.is_empty() && self.current_id() == scope {
                let nodes = list(&self.g()["nodes"]);
                let indices: BTreeMap<_, _> = nodes
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (n["id"].to_string(), i))
                    .collect();
                self.canvas.selected = selection
                    .into_iter()
                    .filter_map(|(id, class)| {
                        let &i = indices.get(&id)?;
                        (nodes[i]["type"] == class).then_some(i)
                    })
                    .collect();
            }
        }
    }
    pub fn may_close(&self) -> bool {
        if self.video_editor.as_ref().is_some_and(|e| !e.may_leave()) {
            return false;
        }
        if self.boxes.as_ref().is_some_and(|e| !e.may_leave()) {
            return false;
        }
        if self.story.as_ref().is_some_and(|e| !e.may_leave()) {
            return false;
        }
        if let Some(editor) = &self.mask
            && (self.busy || !editor.may_leave())
        {
            return false;
        }
        self.confirm_exit()
    }
    pub(crate) fn open(&mut self, path: Option<PathBuf>) -> Result<()> {
        ensure!(
            !self.busy
                && self.mask.is_none()
                && self.director.is_none()
                && self.story.is_none()
                && self.boxes.is_none()
                && self.video_editor.is_none(),
            "请等待当前操作完成"
        );
        if let Some(p) = &path
            && let Some(i) = self.existing(p)
        {
            return self.activate(i);
        }
        let doc = if let Some(p) = &path {
            let data = read_data(p)?;
            if crate::api_import::is_api(&data) {
                let doc = crate::api_import::restore(&data, &self.catalog)?;
                self.add_document(doc, None);
                self.mark_imported(path);
                return Ok(());
            }
            validate(data)?
        } else {
            empty_workflow()
        };
        self.add_document(doc, path);
        Ok(())
    }
    /// 用 Null 标记尚未保存。媒体的路径只用于查看原件和定位标签，
    /// save 只允许复用 JSON 路径，所以必须丢弃 API JSON 的来源路径。
    pub(crate) fn mark_imported(&mut self, source: Option<PathBuf>) {
        self.path = source.filter(|p| embedded_source(p));
        self.saved = V::Null;
        self.dirty = Some(true);
        self.status = format!(
            "已从 API 导入 {} 个节点 · 请另存画布",
            list(&self.doc["nodes"]).len()
        );
    }
    /// 多选、拖放共用加载逻辑。单个损坏文件不会挡住其余可读取的工作流。
    fn open_files(&mut self, paths: Vec<PathBuf>) {
        let mut errors = vec![];
        // 图片、音频和视频既可能含工作流也可能是纯媒体，拖放时优先尝试图元数据。
        // 先打开工作流，媒体异步解码的 busy 状态不会挡住同批其他工作流。
        let mut media = vec![];
        for p in paths {
            match p.to_str().and_then(crate::media::extension) {
                Some(_) if !embedded_source(&p) => media.push(p),
                _ => match self.open(Some(p.clone())) {
                    Ok(()) => {}
                    Err(e) if e.is::<NoGraph>() => media.push(p),
                    Err(e) => errors.push(format!("{e:#}")),
                },
            }
        }
        for p in media {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            if let Err(e) = self.open_media(format!("本地 · {name}"), Some(p)) {
                errors.push(format!("{e:#}"));
            }
        }
        if let Some(first) = errors.first() {
            self.status = format!("{} 份文件无法打开 · {first}", errors.len());
        }
    }
    /// 查看器的来源可能是临时缓存。只在用户点击时从原始字节取图，
    /// 新页不得绑定会随预览清理而消失的临时路径。失败时留在原图。
    fn open_preview_graph(&mut self, source: &crate::gallery::Original) -> Result<()> {
        ensure!(!self.busy, "请等待当前操作完成");
        self.open_embedded_graph(read_data(&source.path)?, source.extension)
    }

    /// 素材拖放可在工作线程预读元数据，确认仍处于同一画布后才新增标签。
    fn open_embedded_graph(&mut self, data: V, extension: &str) -> Result<()> {
        let doc = if crate::api_import::is_api(&data) {
            crate::api_import::restore(&data, &self.catalog)?
        } else {
            validate(data)?
        };
        self.add_document(doc, None);
        self.saved = V::Null;
        self.dirty = Some(true);
        self.status = if audio_metadata(extension) {
            "已从音频打开工作流 · 请另存画布".into()
        } else if video_metadata(extension) {
            "已从视频打开工作流 · 请另存画布".into()
        } else {
            "已从原图打开工作流 · 请另存画布".into()
        };
        Ok(())
    }
    /// 同一 PNG 的画布和执行参数可能不同。用户明确选取 prompt 后才忽略
    /// workflow，先完整校验再切页。新页不能复用原图路径或覆盖原始画布。
    fn open_png_prompt(&mut self, path: &std::path::Path) -> Result<()> {
        ensure!(!self.busy, "请等待当前操作完成");
        let api = read_png_prompt(path)?;
        let doc = crate::api_import::restore(&api, &self.catalog)?;
        self.add_document(doc, None);
        self.mark_imported(None);
        self.status = "已从 PNG 打开执行图 · 自动排版 · 请另存画布".into();
        Ok(())
    }
    fn choose(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter(
                "ComfyUI",
                &[
                    "json", "png", "webp", "mp4", "mov", "m4v", "webm", "mkv", "flac", "mp3",
                    "ogg", "opus",
                ],
            )
            .pick_files()
        {
            // “打开工作流”只读取工作流，缺少元数据的媒体给出明确错误。
            let mut first_error = None;
            for p in paths {
                if let Err(e) = self.open(Some(p)) {
                    first_error.get_or_insert(e);
                }
            }
            if let Some(e) = first_error {
                self.status = format!("工作流打开失败 · {e:#}");
            }
        }
    }
    fn write_document(&mut self, path: &std::path::Path) -> Result<()> {
        // 另存为不可覆盖另一个已打开页，即使目标页目前没有未保存修改。
        ensure!(
            !self.owned_by_other(path),
            "该文件已在另一个标签页打开，请另选文件名"
        );
        save(&self.doc, path)?;
        if let Some(s) = &mut self.inline {
            s.grouped = false;
        }
        self.saved = self.doc.clone();
        self.dirty = Some(false);
        self.remote = None;
        self.path = Some(path.to_owned());
        self.status = "已保存".into();
        Ok(())
    }
    fn save(&mut self, as_new: bool) {
        if self.busy && self.library.writing() {
            self.status = "后端读写中，请稍后保存".into();
            return;
        }
        if !as_new && self.remote.is_some() {
            if let Err(e) = self.library_save(None, false) {
                self.library_error(e);
            }
            return;
        }
        let mut p = self.path.clone().filter(|p| {
            !as_new
                && p.extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("json"))
        });
        if p.is_none() {
            p = rfd::FileDialog::new()
                .add_filter("Workflow", &["json"])
                .set_file_name(
                    self.remote
                        .as_ref()
                        .map(library::Remote::title)
                        .unwrap_or("workflow.json"),
                )
                .save_file();
        }
        if let Some(path) = p
            && let Err(e) = self.write_document(&path)
        {
            self.status = e.to_string();
        }
    }
    pub fn event(&mut self, ctx: &egui::Context, event: Event) {
        match event {
            Event::Run(seq, e) => {
                #[cfg(test)]
                if let Event::Started(stamp) = e.as_ref() {
                    self.test_run_starts.push((*stamp, seq));
                }
                self.run_event(ctx, seq, *e)
            }
            Event::OfferGallery(seq, tab) => {
                // 目录请求跨线程返回时，旧图、已切换的标签或已改变的批次均不得弹窗。
                // 此事件仅打开本地草稿，不会自动访问图库或重试提交。
                if self.tabs.id() == tab
                    && self.serial == seq
                    && self.sub.is_none()
                    && self.board_dialog.is_none()
                    && !self.gallery.opened
                    && self.jobs.viewer.is_none()
                    && self.mask.is_none()
                    && self.story.is_none()
                    && self.boxes.is_none()
                    && self.video_editor.is_none()
                    && self.director.is_none()
                    && self.server_edit.is_none()
                    && self.timing.is_none()
                    && let Some(b) = &self.submitting
                    && b.doc == self.doc
                    && b.pages.is_empty()
                    && b.remaining + 1 == self.repeats
                    && let Err(e) = self.offer_board_run(b.front, &b.targets.clone())
                {
                    self.status = e.to_string();
                }
            }
            Event::OfferRecovery(seq, tab, plan) => self.receive_recovery(seq, tab, *plan),
            Event::OfferPreviews(seq, tab, scope, prefix) => {
                if self.tabs.id() == tab
                    && self.serial == seq
                    && self.sub == scope
                    && self.canvas.prefix == prefix
                    && self
                        .submitting
                        .as_ref()
                        .is_some_and(|b| b.doc == self.doc && b.targets.is_empty())
                    && self.board_dialog.is_none()
                    && self.upgrade_rules.is_none()
                    && self.mask.is_none()
                    && self.director.is_none()
                    && self.story.is_none()
                    && self.boxes.is_none()
                    && self.video_editor.is_none()
                    && self.server_edit.is_none()
                    && !self.gallery.opened
                    && self.jobs.viewer.is_none()
                {
                    self.choose_previews(true);
                }
            }
            Event::History(data, mut entry, mut videos) => {
                // 只在完整重建成功后切换标签，失败时保留用户当前的编辑和预览。
                let imported = crate::api_import::is_api(&data);
                let doc = if imported {
                    match crate::api_import::restore_history(&data, &self.catalog, &mut entry) {
                        Ok(doc) => doc,
                        Err(e) => {
                            self.busy = false;
                            self.status = format!("历史执行图恢复失败 · {e:#}");
                            return;
                        }
                    }
                } else {
                    data
                };
                // API 历史的实例 ID 在导入时会重排。按重建后的真实路径重新绑定，避免错号。
                if imported && !videos.is_empty() {
                    let ids: Vec<_> = entry["outputs"]
                        .as_object()
                        .into_iter()
                        .flat_map(|m| m.keys().cloned())
                        .collect();
                    videos = prompt::branch_inputs(&doc, &self.catalog, &ids)
                        .ok()
                        .map(|api| crate::video_edit::reference::Tags::read(&api, &entry))
                        .unwrap_or_default();
                }
                let sources = backend::Sources {
                    layouts: crate::boxes::sources::requests(&doc, &entry),
                    videos,
                };
                self.add_document(doc, None);
                if imported {
                    self.mark_imported(None);
                }
                self.status = "已恢复工作流，正在读取历史输出…".into();
                let tx = self.tx.clone();
                let base = self.base.clone();
                std::thread::spawn(move || {
                    let end =
                        backend::results(&backend::http(), &base, &entry, sources, &mut |e| {
                            let _ = tx.send(e);
                        });
                    let _ = tx.send(match end {
                        Ok(summary) if imported => {
                            Event::Finished(format!("已恢复 API 执行图 · {summary} · 请另存画布"))
                        }
                        Ok(summary) => Event::Finished(format!("已恢复 · {summary}")),
                        Err(e) => Event::Error(format!("已恢复工作流 · 历史输出不可用 · {e:#}")),
                    });
                });
            }
            Event::Triggers(tab, scope, prefix, original, updated, auto) => {
                self.busy = false;
                // 模型库查询不能覆盖等待期间用户手动编辑、移动或撤销的内容。
                if tab != self.tabs.id()
                    || scope != self.sub
                    || prefix != self.canvas.prefix
                    || original != self.doc
                    || (auto && !self.auto_triggers)
                {
                    self.status = "画布已变更，未写入过期触发词".into();
                } else {
                    if original != updated {
                        // 自动联动与单次 LoRA 编辑共享历史；手动同步则可单独撤销。
                        if !auto {
                            self.checkpoint();
                        }
                        // 词组可能在父图、子图或兄弟图，整份替换与整份撤销保持一致。
                        self.invalidate();
                        self.doc = updated;
                    }
                    self.status = "触发词已同步".into();
                }
            }
            Event::Replacements(rules) => {
                self.busy = false;
                self.upgrade_rules = Some(upgrades::Dialog::new(rules));
            }
            Event::SearchWeights(request, weights) => {
                // 切换服务器后丢弃旧回包。搜索框已有候选时保留排序，避免 Enter 选错行。
                if request == self.weight_request && self.reconnect.is_none() {
                    if let Some(picker) = &mut self.search {
                        picker.weights_arrived(&weights);
                    }
                    self.node_library.weights_arrived(&weights);
                    self.search_weights = weights;
                }
            }
            Event::Catalog(c) => {
                self.recovery = None;
                self.branch_check = None;
                self.path_check = None;
                self.api_dialog = None;
                self.upgrade_rules = None;
                self.status = format!(
                    "已连接 · {} 个节点类型",
                    c.as_object().map_or(0, |m| m.len())
                );
                self.report = None;
                self.finder = None;
                self.inputs = Default::default();
                if let Some(picker) = &mut self.search {
                    picker.refresh();
                }
                self.tabs.refresh_inputs();
                self.sections.invalidate();
                self.completion = models::completion::Completion::online(&self.base, &c);
                self.node_library.refresh();
                self.catalog = c;
                self.geometry = None;
            }
            Event::MaskLoaded(editor) => {
                self.busy = false;
                // 异步操作期间用户可能已展开子图，旧下标可能越界或属于另一份定义。
                let sub = editor.sub.as_deref().and_then(|id| self.locate(id));
                if (editor.sub.is_none() || sub.is_some())
                    && list(&graph(&self.doc, sub)["nodes"]).contains(&editor.node)
                {
                    self.mask = Some(editor);
                    self.status = "遮罩编辑器".into();
                } else {
                    self.status = "原节点已修改，未打开遮罩".into();
                }
            }
            Event::MaskNotice(s) => {
                self.busy = false;
                if let Some(editor) = self.mask.as_mut() {
                    editor.notice = s;
                }
            }
            Event::PreviewInput(outcome) => self.finish_preview_input(ctx, outcome),
            Event::MediaFailed(reason) => {
                self.busy = false;
                self.status = reason;
            }
            Event::MediaOpened(name, poster, source) => {
                self.busy = false;
                self.gallery.input_file(ctx, &name, poster, Some(source));
                self.gallery.open(&crate::gallery::input_key(&name), 0);
                self.status = "媒体已打开".into();
            }
            Event::Uploaded(scope, original, name, image, source) => {
                self.busy = false;
                let sub = scope.as_deref().and_then(|id| self.locate(id));
                let g = graph(&self.doc, sub);
                if (scope.is_none() || sub.is_some())
                    && let Some(i) = list(&g["nodes"]).iter().position(|n| n == &original)
                {
                    self.checkpoint();
                    let node = &mut graph_mut(&mut self.doc, sub)["nodes"][i];
                    crate::upload::assign(node, &name);
                    if original["type"] == "LoadImage" {
                        crate::upload::remember_image(&mut self.catalog, &name);
                    }
                    self.mask = None;
                    self.gallery.input_file(ctx, &name, image, source);
                    self.status = format!("已上传 · {name}");
                } else {
                    self.status = format!("已上传 {name}，原节点已修改，未自动填入");
                }
            }
            Event::Ready => self.busy = false,
            // 直接交付只来自刚恢复的历史标签，正常任务经 deliver_run 带序号分发。
            Event::Issues(items) => self.receive_issues(0, items),
            Event::Seeds(_) | Event::Branch(_) => {}
            Event::Started(_) => {}
            Event::Queued(id) => {
                self.status = format!("已排队 · {id}");
            }
            Event::Overall(Some(count)) => self.overall = Some(count),
            Event::Overall(None) => {
                self.clear_progress();
                self.status = "执行结束 · 正在取得结果".into();
            }
            Event::Progress(id, f, counts) => {
                self.active = id;
                self.progress = f;
                self.status = counts.map_or_else(
                    || format!("执行中 · #{}   {:.0}%", self.active, 100. * f),
                    |v| v.label(&self.active),
                );
            }
            Event::Text(id, value) => {
                self.gallery.text.insert(id, value);
            }
            Event::Live(id, pixels, _) => {
                if self.gallery.live(ctx, id, pixels.image) {
                    self.geometry = None;
                }
            }
            Event::BoxSource(id, delivery) => {
                if let Some((scope, index, next)) = self
                    .gallery
                    .box_sources
                    .accept(ctx, &self.doc, id, *delivery)
                    && self.boxes.is_none()
                    && self.video_editor.is_none()
                    && !self.canvas.drawing_box()
                {
                    self.checkpoint();
                    graph_mut(&mut self.doc, scope)["nodes"][index] = next;
                }
            }
            Event::CompareReady(id, a, b) => self.gallery.compared(id, a, b),
            Event::Output(id, pixels, original, append) => {
                // 同批次后续图片复用网格。不同子图来源的首张结果会改变
                // 父图当前有内容的预览数量，不能沿用上一来源的显示矩形。
                if id.contains(':') && (!append || !self.gallery.nodes.contains_key(&id)) {
                    self.geometry = None;
                }
                self.gallery.insert(ctx, id, pixels, Some(original), append)
            }
            Event::Error(s) | Event::Finished(s) => {
                self.busy = false;
                // 上传和连接失败也走这里。已有任务的进度由它自己的回执清理。
                if !self.runs.contains_key(&self.visible) {
                    self.clear_progress();
                }
                self.status = s;
            }
            Event::Notice(s) => self.status = s,
            Event::Notification(body) => self.alerts.push(body),
        }
    }
    /// busy 只保护会修改文档的请求或等待确认的 POST。已排队的任务可并发跟踪，
    /// 即使用户切换文档也保留取消入口。重连必须等旧服务器的任务全部结束。
    pub(crate) fn working(&self) -> bool {
        self.busy
            || !self.runs.is_empty()
            || self.mux.as_ref().is_some_and(mux::Dialog::busy)
            || self.jobs.history_writing()
            || self.jobs.moving()
            || self.node_library.writing()
            || self.blueprint_writing()
    }
    /// 与原版一致，Shift 只影响这一次提交（含整个批次）。中断只允许
    /// 精确命中本窗口当前执行项，绝不调用可能影响其他用户的全局中断。
    fn run_shortcut(&mut self, mods: egui::Modifiers) {
        if self.block_offline() {
            return;
        }
        if mods.alt {
            if mods.shift {
                return;
            }
            let ids: Vec<_> = self
                .runs
                .values()
                .filter(|id| !id.is_empty())
                .cloned()
                .collect();
            if ids.is_empty() {
                self.status = "本窗口没有正在执行的任务".into();
                return;
            }
            let (base, tx) = (self.base.clone(), self.tx.clone());
            std::thread::spawn(move || {
                let result = jobs::interrupt_owned(&base, &ids)
                    .unwrap_or_else(|e| Event::Notice(format!("中断失败 · {e:#}")));
                let _ = tx.send(result);
            });
        } else {
            self.enqueue(mods.shift);
        }
    }
    fn enqueue(&mut self, front: bool) {
        self.enqueue_targets(front, vec![]);
    }
    fn enqueue_targets(&mut self, front: bool, targets: Vec<String>) {
        if self.busy {
            return;
        }
        if self.runs.len() + self.repeats > jobs::LIMIT {
            self.status = format!(
                "本窗口最多同时跟踪 {} 项，请减少次数或等待已有任务完成",
                jobs::LIMIT
            );
            return;
        }
        match self.offer_board_run(front, &targets) {
            Ok(true) => return,
            Ok(false) => {}
            Err(e) => {
                self.status = e.to_string();
                return;
            }
        }
        self.submit(self.doc.clone(), self.repeats, true, front, targets);
    }
    fn start(&mut self, run: bool) {
        if self.busy || self.block_offline() {
            return;
        }
        if run {
            self.enqueue(false);
            return;
        }
        self.busy = true;
        self.status = "正在读取后端节点目录…".into();
        let (base, tx) = (self.base.clone(), self.tx.clone());
        self.weight_request = self.weight_request.wrapping_add(1);
        let request = self.weight_request;
        std::thread::spawn(move || {
            match backend::catalog(&base) {
                Ok(c) => {
                    let _ = tx.send(Event::Catalog(c));
                    let _ = tx.send(Event::Ready);
                    // 目录可用后再请求静态表，不阻塞运行和编辑。失败不影响现有连接。
                    if let Ok(weights) = backend::search_weights(&base) {
                        let _ = tx.send(Event::SearchWeights(request, weights));
                    }
                }
                Err(e) => {
                    let _ = tx.send(Event::Error(format!("{e:#}")));
                }
            }
        });
    }
    /// 只有上次 POST 得到 ID 才启动下一次；每个批次只下载一次目录。
    /// UI 保留快照，用户在等待时继续编辑也不会改变本批次的执行图。
    fn submit(&mut self, doc: V, count: usize, first: bool, front: bool, targets: Vec<String>) {
        self.submit_batch(
            jobs::Batch {
                doc,
                remaining: count - 1,
                front,
                targets,
                pages: vec![],
            },
            first,
        );
    }

    /// 临时图库候选只应用于即将编译的副本。工作流元数据随同一副本进入历史，
    /// 原件只在排队成功且未发生并发修改时推进种子。
    fn submit_batch(&mut self, batch: jobs::Batch, first: bool) {
        self.submit_checked(batch, first, None);
    }

    fn submit_checked(
        &mut self,
        batch: jobs::Batch,
        first: bool,
        approval: Option<recovery::Approval>,
    ) {
        // 后端按收到 clear 的时刻清空全部历史。避免本窗口新提交的短任务
        // 在请求到达之前完成，导致刚生成的记录也被移除。
        if self.jobs.history_clearing() {
            self.status = "请等待清空历史的回执再提交任务".into();
            return;
        }
        if self.block_offline() {
            return;
        }
        self.busy = true;
        // 新一轮独立批次可能连接了另一台主机，不能跨后端比较时间戳。
        if self.runs.is_empty() {
            self.visible_start = 0;
        }
        self.serial += 1;
        let seq = self.serial;
        self.runs.insert(seq, String::new());
        self.tabs.bind(seq);
        let video_only = self
            .gallery
            .video_request
            .as_ref()
            .filter(|r| r.seq == seq)
            .map(|r| r.id.clone());
        self.begin_check(seq);
        let mut doc = batch.doc.clone();
        for page in &batch.pages {
            page.apply(&mut doc);
        }
        let count = batch.remaining + 1;
        let front = batch.front;
        let targets = batch.targets.clone();
        // 临时候选、局部执行和批次各有自己的确认方式，不能替换成一次整图运行。
        let recoverable =
            count == 1 && batch.pages.is_empty() && targets.is_empty() && approval.is_none();
        self.submitting = Some(batch);
        self.status = format!("正在提交 · 还剩 {count} 项");
        let (base, tx) = (self.base.clone(), self.tx.clone());
        let previous_seeds = self.gallery.seeds.clone();
        let (tab, scope, prefix) = (self.tabs.id(), self.sub, self.canvas.prefix.clone());
        let compile = |doc: &V, catalog: &V, ids: &[String]| -> Result<V> {
            let api = if ids.is_empty() {
                prompt::compile(doc, catalog)
            } else {
                prompt::compile_outputs(doc, catalog, ids)
            }?;
            segments::before_submit(&api, catalog)?;
            Ok(api)
        };
        let compiled = (!first).then(|| compile(&doc, &self.catalog, &targets));
        std::thread::spawn(move || {
            let send = |event| {
                let _ = tx.send(Event::Run(seq, Box::new(event)));
            };
            let work = || -> Result<Event> {
                let mut compiled = match compiled {
                    Some(p) => p?,
                    None => {
                        let catalog = backend::catalog(&base)?;
                        let p = compile(&doc, &catalog, &targets).and_then(|api| {
                            if let Some(approved) = &approval {
                                approved.verify(&doc, &api, &catalog)?;
                            }
                            Ok(api)
                        });
                        // 首次直接按运行时，固定版声明可能刚刚到达。只在编译
                        // 失败、未发出 POST 的分支提供恢复入口，绝不自动重试。
                        let offer = approval.is_none()
                            && p.is_err()
                            && scope.is_none()
                            && list(&doc["nodes"]).iter().any(|n| {
                                crate::board::mismatch(n, &catalog[crate::board::CLASS])
                                    && !crate::board::draw::requested(n)
                            });
                        // 在工作线程上尝试恢复，避免大图阻塞画布。图库继续优先使用
                        // 原有的临时选图器，未识别的无输出草稿仍可手动选择预览端口。
                        let candidate = if p.is_err() && recoverable && !offer && scope.is_none() {
                            recovery::prepare(&doc, &catalog).ok()
                        } else {
                            None
                        };
                        let _ = tx.send(Event::Catalog(catalog));
                        if offer {
                            let _ = tx.send(Event::OfferGallery(seq, tab));
                        } else if let Some(plan) = candidate {
                            let _ = tx.send(Event::OfferRecovery(seq, tab, Box::new(plan)));
                        } else if approval.is_none()
                            && p.as_ref().is_err_and(|e| e.is::<prompt::NoOutput>())
                        {
                            let _ = tx.send(Event::OfferPreviews(seq, tab, scope, prefix));
                        }
                        p?
                    }
                };
                // 批次的原快照仍用于确认种子和检测并发编辑。只同步发送给后端
                // 的工作流元数据，避免派生的 mode 让回执误判为用户编辑。
                let mut metadata = doc;
                crate::switches::Plan::read(&metadata)?.sync(&mut metadata);
                let mut seeds =
                    crate::rgseed::prepare(&mut metadata, &mut compiled, &previous_seeds)?;
                if !targets.is_empty() {
                    send(Event::Branch(
                        compiled
                            .as_object()
                            .context("无效执行图")?
                            .keys()
                            .cloned()
                            .collect(),
                    ));
                }
                if let Some(id) = &video_only {
                    ensure!(
                        crate::video_edit::reference::passthrough(&compiled[id]),
                        "目录已变化，不能提交完整原片"
                    );
                }
                backend::execute_filtered(
                    &base,
                    &metadata,
                    &compiled,
                    front,
                    &targets,
                    video_only.as_deref(),
                    |event| {
                        // 同一通道保证批次收到 Queued 并启动下一项之前已更新种子历史。
                        if matches!(event, Event::Queued(_)) && !seeds.is_empty() {
                            send(Event::Seeds(std::mem::take(&mut seeds)));
                        }
                        send(event)
                    },
                )
            };
            send(work().unwrap_or_else(|e| {
                if let Some(issue) = e.downcast_ref::<crate::issues::Issue>() {
                    send(Event::Issues(vec![issue.clone()]));
                }
                Event::Error(format!("{e:#}"))
            }));
        });
    }
    fn deliver_run(&mut self, ctx: &egui::Context, seq: u64, event: Event) {
        if !self.runs.contains_key(&seq) {
            return;
        }
        let event = if self
            .gallery
            .video_request
            .as_ref()
            .is_some_and(|r| r.seq == seq)
        {
            let Some(event) = self.reference_event(ctx, seq, event) else {
                return;
            };
            event
        } else {
            event
        };
        if let Some(run) = &mut self.inference {
            run.observe(&event);
        }
        if let Some(count) = &mut self.queue_probe
            && matches!(event, Event::Finished(_))
        {
            *count += 1;
        }
        // 每个任务由独立线程下载，开始事件可能跨连接乱序。优先使用服务端
        // 实际执行时间；同毫秒或没有时间戳时保持既有提交顺序规则。
        let visible = seq == self.visible || (self.visible_start == 0 && seq >= self.visible);
        match event {
            Event::Started(stamp)
                if seq >= self.first_visible
                    && (stamp, seq) > (self.visible_start, self.visible) =>
            {
                self.visible = seq;
                self.visible_start = stamp;
                self.clear_progress();
            }
            Event::Started(_) => {}
            Event::Issues(items) => self.receive_issues(seq, items),
            Event::Branch(ids) => {
                self.branches.insert(seq, ids);
            }
            Event::Queued(id) => {
                self.runs.insert(seq, id.clone());
                self.jobs.refresh();
                self.status = format!("已排队 · {id}");
                self.busy = false;
                if let Some(mut batch) = self.submitting.take() {
                    let doc = &mut batch.doc;
                    let same = *doc == self.doc;
                    let changed = if let Some(ids) = self.branches.get(&seq) {
                        prompt::advance_seeds(doc, &self.catalog, Some(ids))
                    } else {
                        prompt::next_seeds(doc, &self.catalog)
                    };
                    if changed && same {
                        self.checkpoint();
                        self.doc = doc.clone();
                    }
                    if batch.remaining > 0 {
                        batch.remaining -= 1;
                        self.submit_batch(batch, false);
                    }
                }
            }
            Event::Finished(msg) | Event::Error(msg) => {
                // 仅提交失败会中断剩余批次。已确认任务的结束不能解锁别的请求。
                let rejected = self.runs.remove(&seq).is_some_and(|id| id.is_empty());
                if rejected {
                    self.submitting = None;
                    self.busy = false;
                }
                self.jobs.refresh();
                if visible || (rejected && seq >= self.first_visible) {
                    // 取消排队项或提交失败不代表它曾占用画布。保留正在
                    // 执行的前一项的高亮与预览资格，直到真正收到新任务事件。
                    if seq == self.visible {
                        self.clear_progress();
                    }
                    self.status = msg;
                }
            }
            // 通知属于已提交任务，不与当前画布的预览权竞争。
            Event::Notification(body) => self.alerts.push(body),
            // 入队回执独立于预览权，否则上一张仍在生成时会丢失下一张的递增值。
            Event::Seeds(used) if seq >= self.first_visible => self.gallery.seeds.extend(used),
            e if visible => {
                // 缺时间戳的旧后端可能直接从缓存或节点事件开始。
                if self.visible != seq {
                    self.clear_progress();
                }
                self.visible = seq;
                // 允许旧任务在新任务排队时继续预览。新任务开始输出后，
                // 丢弃晚到的旧包，尤其不能把两个任务的 append 批次拼接起来。
                if matches!(
                    e,
                    Event::Live(..)
                        | Event::Text(..)
                        | Event::Output(..)
                        | Event::BoxSource(..)
                        | Event::CompareReady(..)
                ) && seq != self.last_output
                {
                    self.last_output = seq;
                    if let Some(ids) = self.branches.get(&seq) {
                        self.gallery.begin_branch(ids);
                    } else {
                        self.gallery.begin_run();
                    }
                    self.geometry = None;
                }
                self.event(ctx, e);
            }
            _ => {}
        }
    }
    fn job_action(&mut self, action: jobs::Action) {
        if self.block_offline() {
            return;
        }
        let (base, tx) = (self.base.clone(), self.tx.clone());
        match action {
            jobs::Action::StopBatch => {
                if let Some(b) = &mut self.submitting {
                    b.remaining = 0;
                }
            }
            jobs::Action::Cancel(id) if self.runs.values().any(|v| v == &id) => {
                std::thread::spawn(move || {
                    let _ = tx.send(
                        backend::cancel(&base, &id)
                            .unwrap_or_else(|e| Event::Notice(format!("取消失败 · {e}"))),
                    );
                });
            }
            jobs::Action::Restore(id) if !self.busy => {
                self.busy = true;
                self.status = "正在读取历史工作流…".into();
                let needs_catalog = !self.catalog.is_object();
                std::thread::spawn(move || {
                    let result = jobs::history(&base, &id).and_then(|event| {
                        // 直接从历史面板打开时，可能还没有连接过目录。仅为
                        // API 任务或带视频来源的历史补读同一后端的目录，按通道顺序先安装再恢复。
                        if needs_catalog && let Event::History(data, _, tags) = &event {
                            if crate::api_import::is_api(data) {
                                let _ = tx.send(Event::Catalog(backend::catalog(&base)?));
                            } else if !tags.is_empty()
                                && let Ok(catalog) = backend::catalog(&base)
                            {
                                // 视频来源校验是可选能力，不能阻止完整历史画布的恢复。
                                let _ = tx.send(Event::Catalog(catalog));
                            }
                        }
                        Ok(event)
                    });
                    let _ = tx.send(
                        result.unwrap_or_else(|e| Event::Error(format!("历史读取失败 · {e:#}"))),
                    );
                });
            }
            _ => {}
        }
    }
    /// 整张图先在副本上校验。与常规改线一样，所有端口变更共用一个撤销点。
    fn repair_tags(&mut self, idx: usize) -> Result<()> {
        let updated =
            crate::tag_combiner::repair(self.g(), idx, &self.catalog[crate::tag_combiner::CLASS])?;
        self.checkpoint();
        *self.edit() = updated;
        self.widget = None;
        self.canvas.cancel_drag();
        self.status = "已按当前后端转换标签端口 · Ctrl+Z 撤销".into();
        Ok(())
    }
    /// 按旧下标一次过滤非连续分组，不能边删边用已经偏移的数组下标。
    fn remove_frames(graph: &mut V, groups: &BTreeSet<usize>) -> Result<()> {
        if groups.is_empty() {
            return Ok(());
        }
        let frames = graph["groups"].as_array_mut().context("无效分组列表")?;
        ensure!(
            groups.last().is_some_and(|i| *i < frames.len()),
            "分组选区已失效"
        );
        let mut index = 0;
        frames.retain(|_| {
            let keep = !groups.contains(&index);
            index += 1;
            keep
        });
        Ok(())
    }
    /// 只有框时不触发节点删除后的端口清理或开关重算。
    fn dissolve_groups(&mut self, groups: &BTreeSet<usize>) -> Result<()> {
        if groups.is_empty() {
            return Ok(());
        }
        let mut updated = self.g().clone();
        Self::remove_frames(&mut updated, groups)?;
        self.checkpoint();
        *self.edit() = updated;
        self.canvas.cancel_drag();
        self.status = format!("已解散 {} 个分组 · 保留节点", groups.len());
        Ok(())
    }
    /// 拖动在手势开始时创建一次历史记录，移动过程中仅更新坐标。
    fn action(&mut self, a: Action) -> Result<()> {
        // 打包、展开及迁移不是手动换线，不允许顺带断开旧文档的下游。
        let manual_links = matches!(
            a,
            Action::Connect(..)
                | Action::Relink(..)
                | Action::Detach(..)
                | Action::DisconnectPort(..)
                | Action::DropMoved(..)
                | Action::DeleteWires
                | Action::Cut
                | Action::Delete
                | Action::Join(..)
                | Action::Branch(..)
        );
        let refresh_switches = matches!(
            a,
            Action::Connect(..)
                | Action::Relink(..)
                | Action::Detach(..)
                | Action::DisconnectPort(..)
                | Action::DropMoved(..)
                | Action::DeleteWires
                | Action::Cut
                | Action::Delete
                | Action::Join(..)
                | Action::Branch(..)
                | Action::Unpack
                | Action::Pack
                | Action::Promote(..)
        );
        let ids = self.canvas.selected.clone();
        match a {
            Action::Checkpoint => self.checkpoint(),
            Action::BoxEdit(i, selected) => self.open_boxes(i, selected)?,
            Action::BoxDrag(hold, p, snap) => {
                let mut n = self.g()["nodes"][hold.index].clone();
                hold.finish(&mut n, p, snap)?;
                if n != self.g()["nodes"][hold.index] {
                    self.apply_widgets(hold.index, n, &[])?;
                }
            }
            Action::CloneNode(index, travel) => {
                let (updated, copy) = crate::clipboard::clone_node(
                    &self.doc,
                    self.sub,
                    index,
                    &self.catalog,
                    travel,
                )?;
                // 子图定义和副本位置随一次手势撤销。后续移动仅更新坐标。
                self.checkpoint();
                self.doc = updated;
                self.canvas.select_clone(copy);
                self.inline = None;
                self.status = "已复制节点 · Ctrl+Z 撤销".into();
            }
            Action::GroupMove(members, d) => members.translate(self.edit(), d)?,
            Action::Color(preset) => {
                let plan = preset.plan(self.g(), &ids, self.canvas.group_selection())?;
                let count = plan.len();
                if count > 0 {
                    self.checkpoint();
                    plan.apply(self.edit());
                }
                self.status = format!("{} · 已更新 {count} 项", preset.label());
            }
            Action::GroupSize(i, size) => {
                let group = &self.g()["groups"][i];
                ensure!(
                    list(&group["bounding"]).len() >= 4
                        && size.is_finite()
                        && size.x.max(size.y) < 1e8,
                    "分组尺寸无效"
                );
                if !crate::canvas::pinned(group) && group["locked"] != true {
                    let b = &mut self.edit()["groups"][i]["bounding"];
                    b[2] = json!(size.x.max(140.));
                    b[3] = json!(size.y.max(80.));
                }
            }
            Action::GroupEdit(i) => {
                self.group_edit = Some((i, text(&self.g()["groups"][i]["title"]).to_string()))
            }
            Action::GroupNew(grid) => self.fit_group(None, grid)?,
            Action::FitGroup(i, grid) => self.fit_group(Some(i), grid)?,
            Action::FitNodes => self.fit_nodes()?,
            Action::Move(d) => {
                let points = self.canvas.points.clone();
                crate::layout::groups::translate_items(self.edit(), &ids, &points, d)?;
            }
            Action::Snap(target, step) => {
                let points = self.canvas.points.clone();
                crate::layout::grid::finish(self.edit(), &ids, &points, target, step)?;
            }
            Action::Resize(i, origin, size) => {
                let node = &self.g()["nodes"][i];
                if crate::canvas::pinned(node) || node["flags"]["collapsed"] == true {
                    return Ok(());
                }
                // 左侧或顶部拖动需要在同一条历史记录中同步位置。右下角只改尺寸，
                // 不应顺带转换高精度坐标、整数表示或扩展保存的对象型 pos。
                let rg = rg_route::compact(node, &self.catalog);
                let n = &mut self.edit()["nodes"][i];
                if pair(&n["pos"]) != [origin.x, origin.y] {
                    set_pair(&mut n["pos"], [origin.x, origin.y]);
                }
                set_pair(&mut n["size"], [size.x, size.y]);
                if rg && (n["properties"].is_object() || n["properties"].is_null()) {
                    set_pair(&mut n["properties"]["size"], [size.x, size.y]);
                }
            }
            Action::Ports(input, index) => {
                ensure!(self.sub.is_some(), "请先进入子图");
                self.ports = Some(crate::subgraph::port_editor::Editor::new(
                    self.g(),
                    input,
                    index,
                ));
            }
            Action::Promote(idx, slot, input) => {
                let doc = crate::subgraph::promote(
                    &self.doc,
                    self.sub.context("请进入子图")?,
                    idx,
                    slot,
                    input,
                    &self.catalog,
                )?;
                self.checkpoint();
                self.doc = doc;
                self.status = "已为所有实例添加子图端口".into();
            }
            Action::Pack | Action::Unpack => {
                let scope = self.current_id();
                let packing = matches!(a, Action::Pack);
                let inactive = ids
                    .first()
                    .is_some_and(|i| matches!(self.g()["nodes"][*i]["mode"].as_i64(), Some(2 | 4)));
                let (doc, selection) = if packing {
                    crate::subgraph::pack(&self.doc, self.sub, &ids, &self.canvas.points)?
                } else {
                    crate::subgraph::unpack(&self.doc, self.sub, &ids, &self.catalog)?
                };
                let old_points = crate::routes::point_ids(self.g());
                self.checkpoint();
                self.doc = doc;
                self.restore_scope(scope);
                self.canvas.points = crate::routes::point_ids(self.g())
                    .difference(&old_points)
                    .copied()
                    .collect();
                self.canvas.selected = selection;
                self.status = if packing {
                    "已转换为子图，双击进入"
                } else if inactive {
                    "已移除子图旁路或禁用状态，内部节点按各自模式运行"
                } else {
                    "已展开子图"
                }
                .into();
            }
            Action::MoveBoundary(name, d) => {
                let b = &mut self.edit()[name]["bounding"];
                if list(b).len() >= 4 {
                    b[0] = json!(num(&b[0]) + d.x);
                    b[1] = json!(num(&b[1]) + d.y);
                }
            }
            // 共用线段的一次操作可能重写多条边，校验完成才交换文档。
            Action::Join(id, other, end) => {
                let mut updated = self.g().clone();
                crate::routes::floating::finish(&mut updated, id, end, Some(other))?;
                self.checkpoint();
                *self.edit() = updated;
                self.canvas.cancel_drag();
            }
            Action::Park(start, pos) => {
                let (updated, id) = crate::routes::floating::park(&self.doc, self.sub, start, pos)?;
                self.checkpoint();
                *self.edit() = updated;
                self.canvas.cancel_drag();
                self.canvas.points.insert(id);
                self.status = "线头已保留 · 从小圆环继续拖线".into();
            }
            Action::Bend(seg, pos) => {
                let (updated, id) = crate::routes::insert(&self.doc, self.sub, seg, pos)?;
                self.checkpoint();
                *self.edit() = updated;
                self.canvas.clear_group();
                self.canvas.selected.clear();
                self.canvas.points.clear();
                self.canvas.points.insert(id);
            }
            Action::Branch(seg, include_end, dest) => {
                let mut updated = self.g().clone();
                crate::routes::branch(&mut updated, seg, include_end, dest)?;
                self.checkpoint();
                *self.edit() = updated;
                self.canvas.points.clear();
            }
            Action::RouteType(i) => {
                let node = legacy::toggle(self.g(), i)?;
                self.checkpoint();
                self.edit()["nodes"][i] = node;
            }
            Action::Relink(start, end) => {
                let mut updated = self.g().clone();
                if !start.apply(&mut updated, end)? {
                    return Ok(());
                }
                self.checkpoint();
                *self.edit() = updated;
                self.canvas.points.clear();
            }
            Action::ExtractParameter(idx, port) => {
                let mode = crate::switches::Plan::read(&self.doc)?.reported(
                    self.sub,
                    idx,
                    &self.g()["nodes"][idx],
                );
                ensure!(mode != 4, "请先解除节点旁路再提取共用参数");
                let (next, source) = crate::primitive::extract(self.g(), idx, port, &self.catalog)?;
                self.checkpoint();
                *self.edit() = next;
                self.canvas.points.clear();
                self.canvas.clear_group();
                self.canvas.selected = vec![source];
                self.widget = None;
                self.inline = None;
                self.status = "已提取共用参数 · 拖动输出可连接更多控件 · Ctrl+Z 撤销".into();
            }
            Action::Connect(a, b) => {
                let mut updated = self.g().clone();
                crate::primitive::attach(&mut updated, a, b, &self.catalog)?;
                self.canvas.points.clear();
                self.checkpoint();
                *self.edit() = updated;
            }
            Action::HideWires | Action::DeleteWires => {
                let Some(selection) = &self.canvas.wires else {
                    return Ok(());
                };
                let count = selection.edges.len();
                let hide = matches!(a, Action::HideWires);
                let next = selection.apply(self.g(), hide)?;
                self.checkpoint();
                *self.edit() = next;
                self.status = format!(
                    "已{} {count} 条连线 · Ctrl+Z 撤销",
                    if hide { "隐藏" } else { "断开" }
                );
            }
            Action::LinkAppearance(id, change) => {
                let mut next = self.g().clone();
                crate::graph::presentation::update(&mut next, &id, change)?;
                if &next != self.g() {
                    self.checkpoint();
                    *self.edit() = next;
                    self.canvas.points.clear();
                }
            }
            Action::DisconnectPort(index, slot, out) => {
                // 端口可同时包含普通线和分线点上的悬空线。先核对完整变更，
                // 再记录一次撤销，保留未受影响的分线点选区。
                let Some((next, count)) =
                    crate::canvas::disconnect_port(&self.doc, self.sub, index, slot, out)?
                else {
                    return Ok(());
                };
                self.checkpoint();
                let points = crate::routes::point_ids(&next);
                self.canvas.points.retain(|id| points.contains(id));
                *self.edit() = next;
                self.status = format!("已断开 {count} 条连线 · Ctrl+Z 撤销");
            }
            Action::DropMoved(ids) => {
                // 只移除本次搬动的普通边。其它共享端口的悬空边不属于本次手势。
                let mut next = self.g().clone();
                for id in ids {
                    disconnect(&mut next, &id);
                }
                if next == *self.g() {
                    return Ok(());
                }
                verify_links(&next)?;
                self.checkpoint();
                let remaining = crate::routes::point_ids(&next);
                self.canvas.points.retain(|id| remaining.contains(id));
                *self.edit() = next;
            }
            Action::Detach(id) => {
                self.checkpoint();
                self.canvas.points.clear();
                disconnect(self.edit(), &id);
            }
            Action::Delete | Action::Cut => {
                if ids.is_empty() && self.canvas.points.is_empty() {
                    return self.dissolve_groups(&self.canvas.selected_groups().clone());
                }
                ensure!(
                    ids.iter().all(|&i| i < list(&self.g()["nodes"]).len()),
                    "节点选区已失效"
                );
                // 重接、分线点与框一起提交。中途失败时原图和重做历史都不变。
                let mut updated = self.g().clone();
                Self::remove_frames(&mut updated, self.canvas.selected_groups())?;
                if !self.canvas.points.is_empty() {
                    crate::routes::remove(&mut updated, &self.canvas.points)?;
                }
                if matches!(a, Action::Cut) {
                    delete(&mut updated, &ids);
                } else {
                    delete_nodes::reconnect_and_delete(&mut updated, &ids)?;
                }
                self.checkpoint();
                *self.edit() = updated;
                self.canvas.cancel_drag();
            }
            Action::AddPreview(i, port) => self.add_preview(i, port)?,
            Action::RunSelected => self.run_selected()?,
            Action::State(change) => self.change_state(change)?,
            Action::Place(op, anchor) => {
                let plan = op.plan(self.g(), &ids, anchor)?;
                let count = plan.len();
                // 空操作不清除重做栈。仅节点位置改变，原选区、分线点、
                // 分组、端口索引和每个节点原有的历史输出全部保留。
                if count > 0 {
                    self.checkpoint();
                    plan.apply(self.edit());
                }
                self.status = format!("{} · 移动 {count} 个节点", op.label());
            }
            Action::Open(i) => {
                let n = &self.g()["nodes"][i];
                if let Some(idx) = subgraphs(&self.doc)
                    .iter()
                    .position(|s| s["id"] == n["type"])
                {
                    let child = self.canvas.output_key(n).map(|id| format!("{id}:"));
                    ensure!(
                        self.parents.len() < 24 && self.sub != Some(idx),
                        "子图嵌套过深或循环引用"
                    );
                    let parent = self.current_id();
                    let id = n["id"].clone();
                    self.parents
                        .push((parent, id, std::mem::take(&mut self.canvas)));
                    self.pending_triggers.clear();
                    self.node_library.cancel();
                    self.sub = Some(idx);
                    self.geometry = None;
                    self.widget = None;
                    self.group_edit = None;
                    self.search = None;
                    self.search_placement = None;
                    self.canvas.prefix = child;
                } else if let Some(id) = self.canvas.preview_key(n)
                    && self.gallery.nodes.contains_key(&id)
                {
                    self.gallery.open(&id, 0);
                } else if let Some(id) = self.canvas.output_key(n)
                    && self.gallery.text.contains_key(&id)
                {
                    self.gallery.text_open = Some(id);
                } else {
                    self.sections = Default::default();
                    self.inspector = true;
                }
            }
            Action::Preview(id, hit) => self.gallery.grid_action(&id, hit),
            Action::Inspect => {
                self.sections = Default::default();
                self.inspector = true;
            }
            Action::Upstream(idx) => self.focus_in_graph(idx),
            Action::Upload(i) => self.upload_file(self.g()["nodes"][i].clone()),
            Action::Media(i) => {
                let name = crate::upload::input_name(&self.g()["nodes"][i]).to_owned();
                let key = crate::gallery::input_key(&name);
                if self.gallery.nodes.contains_key(&key) {
                    self.gallery.open(&key, 0);
                } else {
                    self.open_media(name, None)?;
                }
            }
            Action::Mask(i) => self.load_mask(self.g()["nodes"][i].clone(), None)?,
            Action::SyncTriggers(i) => self.sync_triggers(i),
            Action::Trigger(i, row, edit) => {
                let mut node = self.g()["nodes"][i].clone();
                if edit.apply(&mut node, row)? {
                    prompt::sync_named(&mut node, &self.catalog[extensions::TRIGGER]);
                    self.checkpoint();
                    self.edit()["nodes"][i] = node;
                }
            }
            Action::LoraList(i, edit) => {
                let mut node = self.g()["nodes"].get(i).context("LoRA 节点已移除")?.clone();
                if edit.apply(&mut node)? {
                    let fields = extensions::keys(&node).context("缺少 LoRA 字段")?;
                    prompt::sync_fields(&mut node, &fields);
                    self.checkpoint();
                    self.edit()["nodes"][i] = node;
                    // 只在启用集合或顺序发生变化时查询触发词，拖动中不访问后端。
                    if edit.changes_sources() {
                        self.schedule_triggers(i);
                    }
                }
            }
            Action::LoraWeight(i, row, edit) => {
                let mut node = self.g()["nodes"][i].clone();
                edit.apply(&mut node, row)?;
                let fields = extensions::keys(&node).context("缺少 LoRA 字段")?;
                prompt::sync_fields(&mut node, &fields);
                // 权重不改变启用列表，无须重新查询触发词。
                self.checkpoint();
                self.edit()["nodes"][i] = node;
            }
            Action::ToggleLora(i, row) => {
                let mut n = self.g()["nodes"][i].clone();
                if extensions::toggle(&mut n, row) {
                    let meta = &self.catalog[text(&n["type"])];
                    prompt::sync_named(&mut n, meta);
                    self.checkpoint();
                    self.edit()["nodes"][i] = n;
                    self.schedule_triggers(i);
                }
            }
            Action::Director(idx, slot) => {
                let node = &self.g()["nodes"][idx];
                ensure!(
                    crate::director::Editor::editable(node),
                    "时间线受外部输入控制，请先检查接线"
                );
                let mut editor = crate::director::Editor::read(idx, node)?;
                editor.select(slot);
                self.director = Some(editor);
                self.widget = None;
                self.inline = None;
            }
            Action::RgSeed(idx, button) => {
                let n = &self.g()["nodes"][idx];
                let last = crate::rgseed::last(&self.gallery.seeds, self.g(), n);
                let next = crate::rgseed::edit(n, button, last)?;
                if next != *n {
                    self.checkpoint();
                    self.edit()["nodes"][idx] = next;
                }
            }
            Action::ManualSeed(idx, online) => {
                // 沿用点击时显示的动作。晚到的目录响应不能把离线编辑升级为提交。
                let node = &self.g()["nodes"][idx];
                if online {
                    self.require_server()?;
                    ensure!(
                        self.catalog[crate::controls::EASY].is_object(),
                        "请重新连接后端"
                    );
                    ensure!(
                        !self.busy && self.runs.len() < jobs::LIMIT,
                        "请等待当前请求完成或队列腾出位置"
                    );
                    ensure!(node["mode"] != 2 && node["mode"] != 4, "请先启用种子节点");
                }
                let next = crate::controls::randomize(node)?;
                self.checkpoint();
                self.edit()["nodes"][idx] = next;
                if online {
                    self.submit(self.doc.clone(), 1, true, false, vec![]);
                } else {
                    self.status = "已固定随机种子 · 离线未提交".into();
                }
            }
            Action::UpdateInputs(idx) => {
                let meta = &self.catalog[text(&self.g()["nodes"][idx]["type"])];
                if let Some(updated) = crate::kj::update(self.g(), idx, meta)? {
                    self.checkpoint();
                    *self.edit() = updated;
                    self.widget = None;
                    self.canvas.cancel_drag();
                    self.canvas.selected.push(idx);
                    self.status = "输入端口已更新 · Ctrl+Z 撤销".into();
                } else {
                    self.status = "输入端口数量未改变".into();
                }
            }
            Action::Adjust(i, j, expected, steps) => {
                // 拖动时只在画布预览。放手时重新校验目标，防止拖动期间
                // 联网刷新、种子推进或新接线导致覆盖已变化的值。
                let n = &self.g()["nodes"][i];
                let inherited = crate::primitive::meta(self.g(), n, &self.catalog);
                let meta = inherited
                    .as_ref()
                    .unwrap_or_else(|| crate::controls::editor_meta(n, &self.catalog));
                let fields = prompt::editor_names(subgraphs(&self.doc), n, meta);
                ensure!(
                    crate::canvas::numbers::rules(
                        n,
                        meta,
                        subgraphs(&self.doc),
                        &self.catalog,
                        &fields
                    )
                    .contains(&(j, expected)),
                    "参数或节点声明已变化，请重新调整"
                );
                if let Some(next) = expected.adjust(steps) {
                    let mut edited = n.clone();
                    let mut values = prompt::effective_values(n, meta, &fields).into_owned();
                    if values.is_object() {
                        values[&fields[j]] = next;
                    } else {
                        values[j] = next;
                    }
                    edited["widgets_values"] = values;
                    self.widget = None;
                    self.apply_widgets(i, edited, &fields)?;
                }
            }
            Action::StepChoice(i, j, side) => self.step_choice(i, j, side)?,
            Action::Widget(i, j, pos) => {
                let n = &self.g()["nodes"][i];
                if j == 0 && crate::video_edit::field(n).is_some() {
                    return self.open_video_editor(i);
                }
                let inherited = crate::primitive::meta(self.g(), n, &self.catalog);
                let meta = inherited
                    .as_ref()
                    .unwrap_or_else(|| crate::controls::editor_meta(n, &self.catalog));
                let fields = prompt::editor_names(subgraphs(&self.doc), n, meta);
                if n["type"] == crate::board::CLASS
                    && fields.get(j).is_some_and(|k| k == "selection_data")
                {
                    self.sections = Default::default();
                    self.inspector = true;
                    self.widget = None;
                    return Ok(());
                }
                let values = prompt::effective_values(n, meta, &fields);
                if let Some(k) = fields.get(j)
                    && let value = prompt::value(&values, j, k)
                    && crate::controls::toggleable(n, meta, k, &value)
                    && crate::subgraph::bindings::resolve(subgraphs(&self.doc), n, k, &self.catalog)
                        .is_none_or(|b| crate::controls::options(b.field, b.spec).is_empty())
                {
                    let mut edited = n.clone();
                    let mut data = values.into_owned();
                    let flag = json!(value != true);
                    if data.is_object() {
                        data[k] = flag;
                    } else {
                        data[j] = flag;
                    }
                    edited["widgets_values"] = data;
                    self.widget = None;
                    self.apply_widgets(i, edited, &fields)?;
                } else {
                    self.choice_list = Default::default();
                    self.widget = Some((i, j, pos));
                }
            }
            Action::AddNote(class, pos) => {
                let note = crate::notes::create(class, pos.into());
                self.insert_from_search(note, None)?;
            }
            Action::Search(pos) => self.open_picker(pos, None)?,
            Action::ReleaseLink(wire, behavior, count) => {
                self.release_link(wire, behavior, count)?
            }
            Action::MiddleReroute(endpoint, out, pos) => self.insert_middle(endpoint, out, pos)?,
        }
        if refresh_switches {
            if let Some(old) = self.undo.last()
                && self.sub.is_none_or(|i| i < subgraphs(old).len())
            {
                let prior = graph(old, self.sub);
                let g = graph_mut(&mut self.doc, self.sub);
                if manual_links {
                    legacy::after_links(g, prior);
                    crate::primitive::after_links(g, prior);
                }
                crate::autogrow::after_links(g, prior, &self.catalog);
            }
            crate::switches::after_edit(&mut self.doc, self.sub);
        }
        Ok(())
    }
    /// 端口更新以整个工作流为单位提交。任何父实例校验失败，原文档和撤销栈均不变。
    fn apply_port(
        &mut self,
        input: bool,
        index: usize,
        change: &crate::subgraph::ports::Change,
    ) -> Result<()> {
        let doc = crate::subgraph::ports::edit(
            &self.doc,
            self.sub.context("请进入子图")?,
            input,
            index,
            change,
        )?;
        if doc != self.doc {
            self.checkpoint();
            self.doc = doc;
            self.canvas.cancel_drag();
            self.widget = None;
            self.status = "子图端口已更新".into();
        }
        Ok(())
    }
    fn port_window(&mut self, ctx: &egui::Context) {
        use crate::subgraph::{port_editor::Editor, ports::Change};
        let (Some(mut panel), Some(sub)) = (self.ports.take(), self.sub) else {
            return;
        };
        let change = panel.show(ctx, &self.doc, sub);
        if panel.close {
            ctx.request_repaint();
            return;
        }
        if let Some(change) = change {
            let next = if let Change::Move(to) = &change {
                *to
            } else {
                panel.index
            };
            match self.apply_port(panel.input, panel.index, &change) {
                Ok(()) => panel = Editor::new(self.g(), panel.input, next),
                Err(e) => panel.error = format!("{e:#}"),
            }
            ctx.request_repaint();
        }
        self.ports = Some(panel);
    }
    /// 同一目录下平移、缩放和播放预览复用报告。文档或目录改变时同时作废查找下标。
    fn report(&mut self) -> &crate::compat::Report {
        self.report
            .get_or_insert_with(|| crate::compat::Report::scan(&self.doc, &self.catalog))
    }
    pub fn find_missing(&mut self) {
        if !self.catalog.is_object() {
            self.status = "请连接后端或打开离线目录以检查节点类型".into();
            return;
        }
        let report = self
            .report
            .get_or_insert_with(|| crate::compat::Report::scan(&self.doc, &self.catalog));
        self.finder = Some(crate::finder::Finder::missing(&self.doc, report));
    }
    fn find_node(&mut self) {
        self.finder = Some(crate::finder::Finder::new(
            &self.doc,
            self.sub,
            &self.catalog,
        ));
    }
    /// 搜索和点击上游来源复用同一定位逻辑。只改变相机与选区，
    /// 当前子图实例路径、文档和撤销栈保持不变。
    fn focus_in_graph(&mut self, idx: usize) {
        if idx >= list(&self.g()["nodes"]).len() {
            return;
        }
        self.canvas.cancel_drag();
        self.canvas.selected.push(idx);
        self.canvas.focus_node = Some(idx);
        self.widget = None;
        self.group_edit = None;
    }
    /// 从命令行打开属性，只在当前作用域按文档 ID 定位。编号可能不连续，
    /// 不能把实例 ID 当成数组下标，子图里同号节点也不应选中根图的节点。
    pub fn inspect_node(&mut self, id: &str) -> Result<()> {
        let idx = list(&self.g()["nodes"])
            .iter()
            .position(|n| key(&n["id"]) == id)
            .context("当前画布中没有这个节点 ID")?;
        self.focus_in_graph(idx);
        self.sections = Default::default();
        self.inspector = true;
        Ok(())
    }

    /// 仅为已定位的节点预填筛选框。不会把搜索词写入工作流或状态日志。
    pub(crate) fn filter_parameters(&mut self, query: String) {
        self.sections.invalidate();
        // Manager 使用专用列表。命令行查询只预填草稿，和键入一样需要显式应用。
        if !self.sections.all
            && !self.sections.favorites
            && let [idx] = self.canvas.selected.as_slice()
            && extensions::lora_list(text(&self.g()["nodes"][*idx]["type"]))
        {
            self.completion.preview(query);
        } else {
            self.param_filter.start(query);
        }
    }

    fn locate_window(&mut self, ctx: &egui::Context) {
        use crate::finder::Outcome;
        let Some(finder) = self.finder.as_mut() else {
            return;
        };
        match finder.show(ctx) {
            Outcome::Pending => return,
            Outcome::Close => {}
            Outcome::Jump(scope, idx) => {
                // 同一作用域保留实例前缀，跨图查找遵循底栏的共享定义语义。
                if scope != self.sub {
                    self.navigate(scope);
                }
                self.focus_in_graph(idx);
            }
        }
        self.finder = None;
        ctx.request_repaint();
    }
    /// 文本框仍由 egui 处理普通粘贴，不能把节点元数据作为提示词插入。
    pub(crate) fn canvas_clipboard(&self, ctx: &egui::Context) -> bool {
        !ctx.egui_wants_keyboard_input()
            && self.shortcut_panel.manager_closed()
            && self.inline.is_none()
            && self.upgrade_rules.is_none()
            && self.board_dialog.is_none()
            && self.api_dialog.is_none()
            && self.preview_choices.is_none()
            && self.mux.is_none()
            && self.segments.is_none()
            && self.recovery.is_none()
            && self.branch_check.is_none()
            && self.path_check.is_none()
            && self.mask.is_none()
            && self.director.is_none()
            && self.story.is_none()
            && self.boxes.is_none()
            && self.video_editor.is_none()
            && self.server_edit.is_none()
            && self.group_edit.is_none()
            && self.widget.is_none()
            && self.search.is_none()
            && self.finder.is_none()
            && self.ports.is_none()
            && self.gallery.text_open.is_none()
            && !self.gallery.opened
            && self.jobs.viewer.is_none()
            && self.canvas.note_link.is_none()
            && self.canvas.rename_link.is_none()
            && self.timing.is_none()
    }

    /// 只给当前唯一选中的节点翻页。子图暴露多个批次时，只能明确定位到一个
    /// 展开的批次才响应按键，避免同时改变旁边的输出或隐藏的其他实例。
    fn batch_key(&mut self, ctx: &egui::Context, key: Key) -> bool {
        use crate::gallery::GridHit;
        let [idx] = self.canvas.selected.as_slice() else {
            return false;
        };
        if !self.canvas_clipboard(ctx) || egui::Popup::is_any_open(ctx) {
            return false;
        }
        let node = &self.g()["nodes"][*idx];
        if node["flags"]["collapsed"] == true {
            return false;
        }
        let id = if let Some(sources) = self.geometry.as_ref().and_then(|g| g.exposed.get(idx)) {
            let mut focused = sources.iter().filter(|s| self.gallery.focused(s).is_some());
            let Some(only) = focused.next() else {
                return false;
            };
            if focused.next().is_some() {
                return false;
            }
            only.clone()
        } else {
            let Some(id) = self
                .canvas
                .preview_key(node)
                .filter(|id| self.gallery.focused(id).is_some())
            else {
                return false;
            };
            id
        };
        let hit = match key {
            Key::Escape => GridHit::Back,
            Key::ArrowRight => GridHit::Next,
            Key::ArrowLeft => GridHit::Previous,
            _ => return false,
        };
        self.gallery.grid_action(&id, hit);
        true
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.upgrade_rules.is_some()
            || self.board_dialog.is_some()
            || self.api_dialog.is_some()
            || self.preview_choices.is_some()
            || self.mux.is_some()
            || self.segments.is_some()
            || self.recovery.is_some()
            || self.branch_check.is_some()
            || self.path_check.is_some()
            || self.canvas.note_link.is_some()
            || self.canvas.rename_link.is_some()
            || self.timing.is_some()
            || self.finder.is_some()
            || self.ports.is_some()
            || self.search.is_some()
        {
            return;
        }
        if self.completion.intercept(ctx) || self.param_filter.intercept(ctx) {
            return;
        }
        let key = |k| ctx.input(|i| i.key_pressed(k));
        let mods = ctx.input(|i| i.modifiers);
        if self.gallery.text_open.is_some() {
            if key(Key::Escape) {
                self.gallery.text_open = None;
            }
            return;
        }
        if self.tab_shortcut(ctx) {
            return;
        }
        // 取消放置或拖线后，同一键的自动重复不能继续删除原选区或退出子图。
        // 仅限画布上的这些操作，文本框的退格和方向键仍按原速重复。
        let pressed_once = |k| {
            ctx.input(|i| {
                i.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key { key, pressed: true, repeat: false, .. } if *key == k
                    )
                })
            })
        };
        if pressed_once(Key::Escape) {
            if self.cancel_asset_drag() {
                return;
            }
            if self.canvas.cancel_wire() {
                return;
            }
            if self.canvas.wires.take().is_some() {
                // 子图中的第一次 Esc 只取消框选，不同时返回父图。
                self.canvas.cancel_drag();
                return;
            }
            if self.canvas.triggers.dismiss() || self.canvas.cancel_number() {
                return;
            }
            // 先退出单图，下一次 Esc 才离开子图。已有的拖动取消逻辑仍优先。
            if !self.canvas.dragging() && self.batch_key(ctx, Key::Escape) {
                return;
            }
            if self.sub.is_some()
                && self.group_edit.is_none()
                && self.widget.is_none()
                && self.server_edit.is_none()
                && !ctx.egui_wants_keyboard_input()
                && !egui::Popup::is_any_open(ctx)
            {
                self.back();
                return;
            }
            self.group_edit = None;
            self.server_edit = None;
            self.widget = None;
            self.canvas.cancel_drag();
        }
        if mods.is_none()
            && !self.canvas.dragging()
            && ((key(Key::ArrowLeft) && self.batch_key(ctx, Key::ArrowLeft))
                || (key(Key::ArrowRight) && self.batch_key(ctx, Key::ArrowRight)))
        {
            return;
        }
        // 修改键位后不能继续执行旧快捷键。命令按按下事件中的修饰键匹配，
        // 不按本帧末尾的键盘状态推断，避免松开 Ctrl 后误触其它工具。
        let canvas = self.canvas_clipboard(ctx) && !egui::Popup::is_any_open(ctx);
        if canvas
            && ctx.input(|i| {
                i.events.iter().any(|event| {
                    matches!(event, egui::Event::Key {
                    key: Key::Comma, pressed: true, repeat: false, modifiers, ..
                } if modifiers.command && !modifiers.alt && !modifiers.shift)
                })
            })
        {
            self.shortcut_panel.begin_settings(ctx);
            return;
        }
        if mods.command && mods.shift && !mods.alt && pressed_once(Key::S) {
            self.save(true);
            return;
        }
        if self.widget.is_some() && self.choice_list.opened {
            return;
        }
        if self.dispatch_binding(ctx, canvas) {
            return;
        }
        if ctx.egui_wants_keyboard_input() || self.widget.is_some() {
            return;
        }
        if mods.command && key(Key::F) {
            if mods.shift {
                self.find_missing();
            } else {
                self.find_node();
            }
            return;
        }
        let duplicate = mods.command && key(Key::D);
        let (copy, cut, pasted) = ctx.input(|state| {
            let events = &state.events;
            (
                events.contains(&egui::Event::Copy),
                events.contains(&egui::Event::Cut),
                events.iter().enumerate().find_map(|(i,e)| {
                    if let egui::Event::Paste(s) = e {
                        let connected=i>0 && matches!(&events[i-1],egui::Event::Key{key:Key::V,pressed:true,modifiers,..} if modifiers.shift && modifiers.command && !modifiers.alt);
                        Some((s.clone(),connected))
                    } else {
                        None
                    }
                }),
            )
        });
        let mut data = pasted;
        let groups = self.canvas.selected_groups();
        if (copy || cut || duplicate) && (!self.canvas.selected.is_empty() || !groups.is_empty()) {
            let selection = crate::clipboard::selection_items(
                &self.doc,
                self.sub,
                &self.canvas.selected,
                &self.canvas.points,
                groups,
            );
            let fragment = match selection {
                Ok(f) => f,
                Err(e) => {
                    self.status = format!("无法复制 · {e}");
                    return;
                }
            };
            if duplicate {
                data = Some((fragment.to_string(), false))
            } else if let Err(e) = crate::clipboard::publish(ctx, &fragment) {
                self.status = format!("无法复制 · {e}");
                return;
            }
            if cut && let Err(e) = self.action(Action::Cut) {
                self.status = e.to_string();
            }
        }
        if let Some((data, connected)) = data {
            let at = if duplicate {
                None
            } else {
                ctx.pointer_hover_pos().map(|p| self.canvas.world(p).into())
            };
            match crate::clipboard::paste_with_catalog(
                &self.doc,
                self.sub,
                &data,
                at,
                &self.catalog,
                connected,
            ) {
                Ok((updated, selected, skipped)) => {
                    let new_points = crate::routes::point_ids(graph(&updated, self.sub))
                        .difference(&crate::routes::point_ids(self.g()))
                        .copied()
                        .collect();
                    let frames = list(&self.g()["groups"]).len()
                        ..list(&graph(&updated, self.sub)["groups"]).len();
                    self.checkpoint();
                    self.doc = updated;
                    self.status = match (selected.len(), frames.len()) {
                        (0, m) => format!("已粘贴 {m} 个分组"),
                        (n, 0) => format!("已粘贴 {n} 个节点"),
                        (n, m) => format!("已粘贴 {n} 个节点、{m} 个分组"),
                    };
                    self.canvas.select_groups(frames);
                    if skipped > 0 {
                        self.status
                            .push_str(&format!(" · {skipped} 个上游连接不可用"));
                    }
                    self.canvas.points = new_points;
                    self.canvas.selected = selected;
                }
                Err(e) => self.status = format!("无法粘贴 · {e}"),
            }
        }
        if mods.command && key(Key::Z) {
            self.history(mods.shift);
        }
        if mods.command && key(Key::Y) {
            self.history(true);
        }
        if mods.command && key(Key::A) {
            if self.asset_select_all(ctx) {
                return;
            }
            self.canvas
                .select_groups(0..list(&self.g()["groups"]).len());
            self.canvas.points = crate::routes::Routes::read(self.g())
                .map(|r| r.points.iter().filter_map(|p| p["id"].as_u64()).collect())
                .unwrap_or_default();
            self.canvas.selected = (0..list(&self.g()["nodes"]).len()).collect();
        }
        if (pressed_once(Key::Delete) || pressed_once(Key::Backspace))
            && let Err(e) = self.action(if self.canvas.wires.is_some() {
                Action::DeleteWires
            } else {
                Action::Delete
            })
        {
            self.status = e.to_string();
        }
        // Ctrl+Shift+G 和 Ctrl+Alt+G 是额外的打包、展开命令，独立于 Ctrl+G 分组。
        if mods.command
            && (mods.shift || mods.alt)
            && key(Key::G)
            && let Err(e) = self.action(if mods.shift {
                Action::Pack
            } else {
                Action::Unpack
            })
        {
            self.status = e.to_string();
        }
    }

    /// 单键和 Shift 组合留给编辑器。工作流保存与队列允许 Ctrl 组合，
    /// 画布内多行输入另在 inline_commands 中等文本落地后再提交。
    fn dispatch_binding(&mut self, ctx: &egui::Context, canvas: bool) -> bool {
        use crate::canvas::StateChange;
        let action = ctx.input(|i| {
            i.events.iter().find_map(|event| {
                let egui::Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat: false,
                    ..
                } = event
                else {
                    return None;
                };
                let id = self.shortcut_panel.lookup(*key, *modifiers)?;
                let global = matches!(
                    id,
                    ActionId::Open
                        | ActionId::Save
                        | ActionId::Run
                        | ActionId::Front
                        | ActionId::Interrupt
                );
                if !(canvas || global && modifiers.command) {
                    return None;
                }
                if matches!(id, ActionId::Hand | ActionId::Select) && i.pointer.any_down() {
                    return None;
                }
                Some(id)
            })
        });
        let Some(action) = action else {
            return false;
        };
        use ActionId::*;
        match action {
            Open => self.choose(),
            Save => self.save(false),
            Run | Front | Interrupt => self.run_shortcut(action.run_mods().unwrap()),
            Refresh => {
                if !self.base.is_empty() {
                    self.start(false);
                }
            }
            Assets => self.toggle_assets(),
            Nodes => self.toggle_nodes(),
            Workflows => self.toggle_library(),
            Models => self.toggle_models(),
            Minimap => self.minimap.visible = !self.minimap.visible,
            Panel => self.shortcut_panel.toggle(),
            Hand | Select => self.canvas.set_hand_mode(ctx, action == Hand),
            Fit => self.canvas.frame_selection(),
            FitAll => self.canvas.fit = true,
            ZoomIn | ZoomOut => self.canvas.step_zoom(action == ZoomIn),
            _ => {
                let edit = match action {
                    Pack => self.action(Action::Pack),
                    Group => self.action(Action::GroupNew(crate::layout::grid::Grid::read(ctx))),
                    Pin => self.change_state(StateChange::Pin),
                    Collapse => self.change_state(StateChange::Collapse),
                    Mute => self.change_state(StateChange::Mute),
                    Bypass => self.change_state(StateChange::Bypass),
                    _ => unreachable!(),
                };
                if let Err(e) = edit {
                    self.status = e.to_string();
                }
            }
        };
        true
    }
    pub fn open_models(&mut self, ctx: &egui::Context, snapshot: bool, probe: bool) -> Result<()> {
        self.require_server()?;
        self.models.open = true;
        self.model_probe = probe;
        if snapshot {
            self.recovery = None;
            self.branch_check = None;
            self.path_check = None;
            self.sections.invalidate();
            self.catalog = backend::catalog(&self.base)?;
            self.node_library.refresh();
            self.completion = models::completion::Completion::online(&self.base, &self.catalog);
            self.report = None;
            self.finder = None;
            self.geometry = None;
            self.models.preload(ctx, &self.base)?;
        } else {
            self.start(false);
        }
        Ok(())
    }
    fn focus_models(&mut self, kind: usize, loader: usize) {
        if self.block_offline() {
            return;
        }
        self.node_library.hide();
        self.library.hide();
        self.models.focus(kind, loader);
        self.widget = None;
        if self.catalog.is_null() {
            self.start(false);
        }
    }
    fn schedule_triggers(&mut self, i: usize) {
        if !self.auto_triggers || !extensions::lora_list(text(&self.g()["nodes"][i]["type"])) {
            return;
        }
        let id = self.g()["nodes"][i]["id"].clone();
        if !self.pending_triggers.contains(&id)
            && models::triggers::plan(&self.doc, &self.catalog, self.sub, i).is_ok()
        {
            self.pending_triggers.push(id);
        }
    }
    fn poll_triggers(&mut self) {
        if !self.auto_triggers {
            self.pending_triggers.clear();
            return;
        }
        while !self.busy && !self.pending_triggers.is_empty() {
            let id = self.pending_triggers.remove(0);
            if let Some(i) = list(&self.g()["nodes"])
                .iter()
                .position(|n| n["id"] == id && extensions::lora_list(text(&n["type"])))
            {
                self.fetch_triggers(i, true);
            }
        }
    }
    fn sync_triggers(&mut self, i: usize) {
        self.fetch_triggers(i, false);
    }
    fn fetch_triggers(&mut self, i: usize, auto: bool) {
        if self.busy || self.block_offline() {
            return;
        }
        // 在 UI 线程借用目录做一次只读寻址。网络线程只持有文档快照和已校验的相对名。
        let plan = match models::triggers::plan(&self.doc, &self.catalog, self.sub, i) {
            Ok(plan) => plan,
            Err(err) => {
                self.status = format!("无法同步触发词 · {err:#}");
                return;
            }
        };
        self.busy = true;
        self.status = "正在查询触发词…".into();
        let (tab, scope, prefix) = (self.tabs.id(), self.sub, self.canvas.prefix.clone());
        let (doc, base, tx) = (self.doc.clone(), self.base.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let event = match models::triggers::sync(&base, &doc, plan) {
                Ok(updated) => Event::Triggers(tab, scope, prefix, doc, updated, auto),
                Err(e) => Event::Error(format!("无法同步触发词 · {e:#}")),
            };
            let _ = tx.send(event);
        });
    }

    /// 拖放始终创建新节点；应用按钮或双击卡片才替换已有参数。
    /// 与普通节点编辑共用撤销栈，失败时既不丢失选区也不清空重做历史。
    fn apply_model(&mut self, index: usize, replace: bool, at: Pos2) -> Result<()> {
        let kind = self.models.kind;
        let mut loader = self.models.loader;
        let model = self.models.entries.get(index).context("模型列表已刷新")?;
        let mut existing = None;
        if replace {
            let &[i] = self.canvas.selected.as_slice() else {
                anyhow::bail!("请选择一个加载节点");
            };
            let n = &self.g()["nodes"][i];
            if models::KINDS[kind].loaders[loader].0 != n["type"] {
                loader = models::KINDS[kind]
                    .loaders
                    .iter()
                    .position(|&(class, _)| class == n["type"])
                    .context("节点类型与模型分类不匹配")?;
            }
            let (class, field) = models::KINDS[kind].loaders[loader];
            if self.sub.is_some()
                && list(&n["inputs"])
                    .iter()
                    .any(|p| p["name"] == field && !p["link"].is_null())
            {
                let (id, instance_id, _) = self
                    .parents
                    .last()
                    .context("请在底栏选择子图实例，再替换已提升的模型")?;
                let scope = id
                    .as_deref()
                    .map(|s| self.locate(s).context("父图已不存在"))
                    .transpose()?;
                let (idx, parent) = list(&graph(&self.doc, scope)["nodes"])
                    .iter()
                    .enumerate()
                    .find(|(_, p)| p["id"] == *instance_id)
                    .context("原实例已不存在")?;
                let candidate = models::instance_update(
                    self.g(),
                    n,
                    parent,
                    &self.catalog[class],
                    field,
                    model,
                )?;
                if parent != &candidate {
                    self.checkpoint();
                    graph_mut(&mut self.doc, scope)["nodes"][idx] = candidate;
                }
                self.widget = None;
                self.status = "已更新父图实例的模型，内部连线保持不变".into();
                return Ok(());
            }
            existing = Some((i, n));
        }
        let n = models::assign(
            existing.map(|(_, n)| n),
            &self.catalog,
            kind,
            loader,
            model,
            at.into(),
        )?;
        if let Some((i, old)) = existing {
            if old == &n {
                self.status = "已使用该模型".into();
                return Ok(());
            }
            self.checkpoint();
            self.edit()["nodes"][i] = n;
            self.schedule_triggers(i);
        } else {
            let mut g = self.g().clone();
            let i = insert(&mut g, n)?;
            self.checkpoint();
            *self.edit() = g;
            self.canvas.points.clear();
            self.canvas.clear_group();
            self.canvas.selected = vec![i];
        }
        self.status = if replace {
            "已应用模型"
        } else {
            "已创建模型加载节点"
        }
        .into();
        self.widget = None;
        Ok(())
    }
    /// 打开旧图时可能还没有插件目录。重试采用一次撤销点，失败不改原图。
    fn convert_proxies(&mut self) -> Result<()> {
        let std::borrow::Cow::Owned(doc) =
            crate::subgraph::proxy::migrate(&self.doc, &self.catalog)?
        else {
            return Ok(());
        };
        self.checkpoint();
        self.doc = doc;
        self.geometry = None;
        self.widget = None;
        self.status = "已转换旧代理控件 · Ctrl+Z 撤销".into();
        Ok(())
    }

    fn repair(&mut self) -> Result<()> {
        let (fixed, count) = repair_outputs(self.g())?;
        if count > 0 {
            self.checkpoint();
            *self.edit() = fixed;
        }
        self.status = format!("连线检查通过，修复了 {count} 个输出端口");
        Ok(())
    }
    /// 只释放前端临时资源。既不删除本地源文件，也不向后端发送卸载模型、
    /// 清历史或中止任务的命令。可见的输入和侧栏缩略图会按需重新请求。
    fn clear_previews(&mut self) -> Result<()> {
        ensure!(!self.working() && self.mask.is_none(), "请先结束当前操作");
        self.gallery.clear_media();
        self.tabs.clear_background(false);
        self.inputs = Default::default();
        self.library.hide();
        self.jobs.clear_previews();
        self.node_library.refresh();
        self.models.clear_previews();
        self.geometry = None;
        self.status = "已清理前端预览缓存 · 可见缩略图将按需加载".into();
        Ok(())
    }
    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            ui.add_space(7.);
            ui.label(RichText::new("Better-CUI").strong().size(18.));
            ui.separator();
            ui.menu_button("文件", |ui| {
                if ui
                    .add_enabled(!self.working(), Button::new("后端地址…"))
                    .clicked()
                {
                    self.server_edit = Some(self.server_address().to_owned());
                    ui.close();
                }
                self.catalog_menu(ui);
                if ui.selectable_label(self.node_library.open,"节点库   N").clicked(){
                    self.toggle_nodes();
                    ui.close();
                }
                if ui.add_enabled(self.reconnect.is_none(),Button::selectable(self.library.open,"后端工作流库   W")).clicked(){
                    self.toggle_library();
                    ui.close();
                }
                if ui.button("定位节点…   Ctrl+F").clicked() {
                    self.find_node();
                    ui.close();
                }
                if ui
                    .add_enabled(
                        self.catalog.is_object(),
                        Button::new("缺失节点…   Ctrl+Shift+F"),
                    )
                    .clicked()
                {
                    self.find_missing();
                    ui.close();
                }
                if ui.add_enabled(self.catalog.is_object(),Button::new("检查模型路径…"))
                    .on_disabled_hover_text("请连接后端或打开离线节点目录")
                    .on_hover_text("核对主图和子图中保存的文件名，不运行工作流").clicked(){
                    if let Err(e)=self.check_model_paths(false){self.status=e.to_string();}
                    ui.close();
                }
                if ui.add_enabled(self.catalog.is_object() && !self.working(),Button::new("创建兼容副本…"))
                    .on_disabled_hover_text("请先打开节点目录并等待当前操作结束")
                    .on_hover_text("核对控件、选图或文本预览，只创建未保存的新标签").clicked(){
                    self.offer_recovery();
                    ui.close();
                }
                // 窄窗口没有独立的分支菜单，文件菜单仍提供相同的只读检查入口。
                self.branch_check_button(ui);
                if ui.add_enabled(!self.working() && self.reconnect.is_none(),Button::new("升级旧节点…")).clicked(){
                    if let Err(e)=self.upgrades(ui.ctx(),false){self.status=e.to_string()}
                    ui.close();
                }
                if ui.button("新建工作流   Ctrl+N").clicked() {
                    if let Err(e) = self.open(None) {
                        self.status = e.to_string();
                    }
                    ui.close();
                }
                if ui.add_enabled(!self.busy,Button::new("关闭工作流   Ctrl+W")).clicked(){
                    self.close_current();
                    ui.close();
                }
                if ui.button(self.shortcut_panel.label(ActionId::Open,"打开…")).clicked() {
                    self.choose();
                    ui.close();
                }
                // 打开工作流只读元数据。只有用户明确要求查看来源时才解码媒体。
                if let Some(path)=self.path.as_ref().filter(|p|embedded_source(p)).cloned() {
                    let ext=path.extension().and_then(|e|e.to_str()).unwrap_or_default();
                    let source=if audio_metadata(ext){"工作流原音频"}else if video_metadata(ext){"工作流原视频"}else{"工作流原图"};
                    let label=format!("查看{source}");
                    if ui.add_enabled(!self.busy,Button::new(label))
                        .on_hover_text("查看当前工作流来源文件，不运行或上传。").clicked(){
                        let name=format!("{source} · {}",path.file_name().unwrap_or_default().to_string_lossy());
                        if let Err(e)=self.open_media(name,Some(path.clone())){self.status=e.to_string();}
                        ui.close();
                    }
                    if path.extension().is_some_and(|ext|ext.eq_ignore_ascii_case("png"))
                        && ui.add_enabled(!self.busy,Button::new("打开原图执行图"))
                            .on_hover_text("读取 PNG 的 prompt，在新标签恢复执行参数和连线，不执行任务").clicked(){
                        if let Err(e)=self.open_png_prompt(&path){self.status=format!("{e:#}");}
                        ui.close();
                    }
                }
                self.segments_button(ui);
                if ui.add_enabled(!self.working() && !crate::media::internal_only(),Button::new("合并视频与音轨…"))
                    .on_disabled_hover_text("请等待当前操作完成，并允许使用外部 FFmpeg")
                    .clicked(){
                    self.mux = Some(Default::default());
                    ui.close();
                }
                if ui.add_enabled(!self.busy,Button::new("打开本地图片或音视频…")).clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter(
                            "媒体",
                            &[
                                "png", "jpg", "jpeg", "mp4", "mov", "m4v", "webm", "mkv", "avi", "gif", "webp", "flac", "wav",
                                "mp3", "m4a", "ogg", "opus",
                            ],
                        )
                        .pick_file()
                        && let Err(e) = self.open_media(format!("本地 · {}",path.file_name().unwrap_or_default().to_string_lossy()),Some(path))
                    {
                        self.status = e.to_string();
                    }
                    ui.close();
                }
                if crate::subgraph::proxy::pending(&self.doc)
                    && ui.add_enabled(!self.working(),Button::new("转换旧代理控件")).on_hover_text("使用已连接的节点目录恢复子图输入，可撤销").clicked() {
                    if let Err(e)=self.convert_proxies() {self.status=format!("未转换旧代理控件 · {e}");}
                    ui.close();
                }
                if ui
                    .button("检查并修复当前图连线")
                    .on_hover_text("仅同步输出引用，可撤销。不会自动保存。")
                    .clicked()
                {
                    if let Err(e) = self.repair() {
                        self.status = format!("连线异常，未修改 · {e}");
                    }
                    ui.close();
                }
                ui.menu_button("清理预览缓存…",|ui|{
                    ui.set_max_width(290.);
                    ui.label("关闭所有标签的媒体预览并释放临时副本。需要导出的预览请先保存。保留工作流、文本、后端文件和模型。");
                    if ui.add_enabled(!self.working() && self.mask.is_none(),Button::new("清理前端缓存")).on_disabled_hover_text("请先结束当前操作").clicked(){
                        if let Err(e)=self.clear_previews(){ self.status=e.to_string(); }
                        ui.close();
                    }
                });
                if ui.button(self.shortcut_panel.label(ActionId::Save,"保存")).clicked() {
                    self.save(false);
                    ui.close();
                }
                if ui.button("另存为…").clicked() {
                    self.save(true);
                    ui.close();
                }
                if ui.add_enabled(self.catalog.is_object(),Button::new("导出 API 格式…"))
                    .on_disabled_hover_text("请先连接后端或打开离线节点目录")
                    .on_hover_text("导出完整工作流的节点参数，不提交任务")
                    .clicked(){
                    if let Err(e)=self.prepare_api(){self.status=format!("无法导出 API · {e:#}");}
                    ui.close();
                }
            });
            if self.tab_count()==1 {
            let name = self
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .or_else(||self.remote.as_ref().map(library::Remote::title))
                .unwrap_or(if self.doc["nodes"][0].is_null() {
                    "未命名"
                } else {
                    "工作流"
                });
            let short: String = name
                .chars()
                .take(if ui.available_width() < 850. { 6 } else { 22 })
                .collect();
            ui.label(format!(
                "{}{}",
                short,
                if *self.dirty.get_or_insert_with(|| self.doc != self.saved) {
                    " *"
                } else {
                    ""
                }
            ))
            .on_hover_text(name);
            }
            ui.separator();
            if ui
                .add_enabled(!self.undo.is_empty(), Button::new("撤销"))
                .clicked()
            {
                self.history(false);
            }
            if ui
                .add_enabled(!self.redo.is_empty(), Button::new("重做"))
                .clicked()
            {
                self.history(true);
            }
            if ui.button("适应  F").clicked() {
                self.canvas.fit = true;
            }
            if ui.button("＋ 节点").clicked() {
                let _ = self.action(Action::Search(self.canvas.world(self.canvas.center)));
            }
            let online = self.reconnect.is_none();
            if ui.available_width()>810. && ui.selectable_label(self.node_library.open,"节点库").on_hover_text("浏览分类、搜索和拖入节点   N").clicked(){
                self.toggle_nodes();
            }
            if ui.available_width()>730. && ui.add_enabled(online,Button::selectable(self.library.open,"工作流库")).on_hover_text("浏览后端保存的工作流   W").clicked(){
                self.toggle_library();
            }
            if ui.available_width()>800. && ui.add_enabled(online,Button::selectable(self.assets.is_some(),"素材")).on_hover_text("生成和导入的素材   A").clicked(){
                self.toggle_assets();
            }
            if ui.add_enabled(online, Button::selectable(self.models.open, "模型")).on_hover_text("模型库   M").clicked() {
                self.toggle_models();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(6.);
                if ui.available_width()>580. {
                    self.branch_menu(ui);
                }
                let front=ui.input(|i|i.modifiers.shift);
                let label=if front {"优先运行".to_owned()}else{self.shortcut_panel.label(ActionId::Run,"运行")};
                if ui
                    .add_enabled(
                        online && !self.busy,
                        Button::new(RichText::new(label).strong().color(C::WHITE))
                            .fill(C::from_rgb(44, 100, 208)),
                    )
                    .on_disabled_hover_text(if online {"请等待当前操作"} else {"当前使用离线目录，请先连接后端"})
                    .on_hover_text(self.shortcut_panel.label(ActionId::Front,"Shift+单击优先排队 · 不打断正在运行的任务"))
                    .clicked()
                {
                    self.enqueue(front);
                }
                ui.add(
                    egui::DragValue::new(&mut self.repeats)
                        .range(1..=jobs::LIMIT)
                        .suffix(" 次"),
                )
                .on_hover_text("连续提交次数，确认排队后推进种子");
                let label = if self.runs.is_empty() {
                    "任务".into()
                } else {
                    format!("任务 {}", self.runs.len())
                };
                if ui.add_enabled(online, Button::selectable(self.jobs.open, label)).clicked() {
                    if self.jobs.open {
                        self.jobs.close();
                    } else {
                        self.jobs.open = true;
                        self.jobs.refresh();
                    }
                }
                ui.toggle_value(&mut self.inspector, "属性");
                if ui
                    .add_enabled(
                        !self.busy,
                        Button::new(if online && self.catalog.is_object() {
                            "刷新节点"
                        } else {
                            "连接后端"
                        }),
                    )
                    .on_hover_text(self.server_address())
                    .clicked()
                {
                    if online {
                        self.start(false);
                    } else {
                        self.server_edit = Some(self.server_address().to_owned());
                    }
                }
                if !self.gallery.text.is_empty() && ui.button("文本输出").clicked() {
                    self.gallery.text_open = self.gallery.text.keys().next().cloned();
                }
                if !self.gallery.nodes.is_empty() && ui.button("查看预览").clicked() {
                    self.gallery.latest();
                }
            });
        });
    }
    /// 编辑时只读图像。节点快照在加载结束和写入时各验证一次，避免异步回包
    /// 覆盖用户刚调整的输入。选取本地文件时不接触网络。
    fn load_mask(&mut self, node: V, path: Option<PathBuf>) -> Result<()> {
        ensure!(!self.busy, "请等待当前请求完成");
        if path.is_none() {
            self.require_server()?;
        }
        ensure!(
            path.is_some() || !mask::filename(&node).is_empty(),
            "请先指定一张图片"
        );
        self.busy = true;
        self.status = "正在读取遮罩原图…".into();
        let (sub, base, tx) = (self.current_id(), self.base.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let image = match path {
                Some(p) => mask::local(&p).map(|img| mask::Editor::new(img, node, sub)),
                None => mask::Editor::open(&base, node, sub),
            };
            let _ = tx.send(match image {
                Ok(editor) => Event::MaskLoaded(Box::new(editor)),
                Err(e) => Event::Error(format!("原图读取失败 · {e:#}")),
            });
        });
        Ok(())
    }
    fn mask_action(&mut self, a: mask::Action) {
        let Some(editor) = &mut self.mask else {
            return;
        };
        if self.busy {
            return;
        }
        let tx = self.tx.clone();
        match a {
            mask::Action::Back => {
                if editor.may_leave() {
                    self.mask = None;
                    self.status = "已返回画布".into();
                }
            }
            mask::Action::Export => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("PNG", &["png"])
                    .set_file_name("masked.png")
                    .save_file()
                {
                    self.busy = true;
                    editor.notice = "正在导出 PNG…".into();
                    let export = editor.export();
                    std::thread::spawn(move || {
                        let message = match export.save(&path) {
                            Ok(()) => format!("已导出 · {}", path.display()),
                            Err(e) => format!("导出失败 · {e:#}"),
                        };
                        let _ = tx.send(Event::MaskNotice(message));
                    });
                }
            }
            mask::Action::Apply if self.reconnect.is_some() => {
                editor.notice = "离线模式下请导出为本地 PNG".into();
            }
            mask::Action::Apply => {
                let export = editor.export();
                let (node, sub, base) =
                    (editor.node.clone(), editor.sub.clone(), self.base.clone());
                self.busy = true;
                editor.notice = format!("正在上传至 {base}…");
                std::thread::spawn(move || {
                    let result = export.upload(&base, sub, node);
                    let _ = tx.send(
                        result.unwrap_or_else(|e| Event::MaskNotice(format!("应用失败 · {e:#}"))),
                    );
                });
            }
        }
    }
    /// 仅当用户点播放或打开本地媒体时读取完整文件，打开工作流不预下载大型视频。
    fn open_media(&mut self, name: String, local: Option<PathBuf>) -> Result<()> {
        ensure!(!self.busy, "请等待当前请求完成");
        if local.is_none() {
            self.require_server()?;
        }
        // 远程输入名可能带有 [input] 等标记；缓存仍用完整键，扩展名只看文件部分。
        let desc = local
            .is_none()
            .then(|| mask::descriptor(&name))
            .transpose()?;
        let filename = desc
            .as_ref()
            .map(|d| text(&d["filename"]))
            .unwrap_or(&name)
            .to_owned();
        ensure!(
            local.is_some() || crate::media::extension(&filename).is_some(),
            "请选择后端支持的音视频文件"
        );
        let (tx, base) = (self.tx.clone(), self.base.clone());
        self.busy = true;
        self.status = "正在载入媒体…".into();
        std::thread::spawn(move || {
            let load = || -> Result<_> {
                if let Some(p) = local {
                    return crate::media::local(&p);
                }
                let url = backend::image_url(&base, desc.as_ref().context("缺少媒体文件描述")?)?;
                let mut response = backend::http().get(&url).call()?;
                crate::media::read(
                    &filename,
                    response
                        .body_mut()
                        .with_config()
                        .limit((1 << 30) + 1)
                        .reader(),
                )
            };
            let result = match load() {
                Ok((poster, source)) => Event::MediaOpened(name, poster, source),
                Err(e) => Event::MediaFailed(format!("媒体读取失败 · {e:#}")),
            };
            let _ = tx.send(result);
        });
        Ok(())
    }
    fn upload_file(&mut self, original: V) {
        if self.block_offline() {
            return;
        }
        let media = crate::upload::media_field(text(&original["type"])).is_some();
        let filter: &[&str] = if !media {
            &["png", "jpg", "jpeg", "webp"]
        } else if original["type"] == "LoadAudio" {
            &["wav", "flac", "mp3", "m4a", "ogg", "opus", "aac"]
        } else {
            &["mp4", "webm", "mov", "mkv", "avi", "m4v"]
        };
        if !self.busy
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("上传文件", filter)
                .pick_file()
        {
            let tx = self.tx.clone();
            let base = self.base.clone();
            let sub = self.current_id();
            self.busy = true;
            self.status = "正在上传文件…".into();
            std::thread::spawn(move || {
                let result = if media {
                    crate::upload::media(&base, &path, sub, original)
                } else {
                    crate::upload::send(&base, &path, sub, original)
                };
                let _ = tx.send(result.unwrap_or_else(|e| Event::Error(format!("上传失败 · {e}"))));
            });
        }
    }
    fn inspector(&mut self, ui: &mut Ui) {
        ui.add_space(6.);
        if self.parameter_sections(ui) {
            return;
        }
        let Some(&idx) = self.canvas.selected.last() else {
            self.param_filter = Default::default();
            ui.heading("节点属性");
            ui.separator();
            ui.label("在画布上选择节点以编辑参数");
            return;
        };
        if let Some(count) = &mut self.inspect_paints {
            *count += 1;
        }
        let mut n = self.g()["nodes"][idx].clone();
        let class = text(&n["type"]).to_owned();
        let owner =
            ui.make_persistent_id(("parameter-search", self.sub, idx, key(&n["id"]), &class));
        let filterable = !extensions::lora_list(&class) && class != extensions::SHOW;
        let reset_scroll = self.param_filter.header(ui, owner, filterable);
        ui.separator();
        // 静态声明只让离线编辑器理解控件，不能据此推断设备上已安装插件或权重。
        let declaration = &self.catalog[&class];
        if self.reconnect.is_some() && declaration["better_cui_static_only"] == true {
            ui.colored_label(egui::Color32::YELLOW, "静态声明 · 插件和模型未核实");
            if declaration["better_cui_source_conflict"].is_string() {
                ui.label("保存的插件来源与版本冲突，启用前请连接后端核对端口。");
            }
        }
        if let Some((kind, loader)) = models::target(&n)
            && ui
                .add_enabled(self.reconnect.is_none(), Button::new("在模型库中选择…"))
                .clicked()
        {
            self.focus_models(kind, loader);
        }
        if matches!(
            class.as_str(),
            extensions::TRIGGER | extensions::LOADER | extensions::STACKER | extensions::COMBINER
        ) && ui
            .add_enabled(
                !self.busy && self.reconnect.is_none(),
                Button::new("同步触发词"),
            )
            .on_hover_text("按连线同步已启用的 LoRA，支持跨子图。共享节点的词源必须一致")
            .clicked()
        {
            self.sync_triggers(idx);
        }
        if class == crate::h3::MANIFEST && self.catalog[&class]["category"] == "Better-CUI/compat" {
            self.segments_button(ui);
            ui.weak("仅拼接已有输出时请新建拼接工作流。自动拼接要求导演台分段导出并完整运行。");
        }
        if crate::upload::media_field(&class).is_some() {
            ui.add_enabled_ui(!self.busy && self.reconnect.is_none(), |ui| {
                if ui.button("上传音视频…").on_hover_text(&self.base).clicked() {
                    self.upload_file(n.clone());
                }
                if ui.button("播放预览").clicked()
                    && let Err(e) = self.action(Action::Media(idx))
                {
                    self.status = e.to_string();
                }
            });
        }
        if class == "LoadImage" {
            ui.add_enabled_ui(!self.busy, |ui| {
                if ui
                    .add_enabled(self.reconnect.is_none(), Button::new("上传图片…"))
                    .on_hover_text(format!("发送至 {}", self.base))
                    .clicked()
                {
                    self.upload_file(n.clone());
                }
                if ui
                    .add_enabled(self.reconnect.is_none(), Button::new("编辑遮罩…"))
                    .on_hover_text(format!("从 {} 读取原图", self.base))
                    .clicked()
                    && let Err(e) = self.load_mask(n.clone(), None)
                {
                    self.status = e.to_string();
                }
                if ui.button("从本地图片绘制遮罩…").clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .add_filter("图片", &["png", "jpg", "jpeg", "webp"])
                        .pick_file()
                    && let Err(e) = self.load_mask(n.clone(), Some(path))
                {
                    self.status = e.to_string();
                }
            });
        }
        let inherited = crate::primitive::meta(self.g(), &n, &self.catalog);
        let meta = inherited
            .as_ref()
            .unwrap_or_else(|| crate::controls::editor_meta(&n, &self.catalog));
        let fields = prompt::editor_names(subgraphs(&self.doc), &n, meta);
        let before = prepare_widgets(&mut n, meta, &fields);
        // 实例的 type 是定义 UUID。显示定义名称，悬停仍可查看完整协议值。
        let kind = subgraphs(&self.doc)
            .iter()
            .find(|d| d["id"] == class)
            .map(|d| {
                d["name"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .unwrap_or("子图")
            })
            .unwrap_or(&class);
        ui.add(
            egui::Label::new(RichText::new(format!("#{}  {}", key(&n["id"]), kind)).color(BLUE))
                .truncate(),
        )
        .on_hover_text(&class);
        if crate::compat::unknown(&n, &self.catalog, subgraphs(&self.doc)) {
            ui.colored_label(C::LIGHT_RED, "后端未注册此类型");
            ui.label(format!("文件标注来源 · {}", crate::compat::source(&n)));
        }
        if class == extensions::SHOW
            && let Some(updated) = show_cache::choose(ui, &self.g()["nodes"][idx])
        {
            // 只提交一次完整的缓存选择。避免后面的通用控件把临时副本写回。
            self.checkpoint();
            self.edit()["nodes"][idx] = updated;
            self.status = "已统一 ShowText 显示记录 · Ctrl+Z 可撤销".into();
            return;
        }
        if let Some(field) = crate::video_edit::field(&n) {
            ui.weak(crate::video_edit::summary(&n, field));
            if ui
                .button(if field == "trim" {
                    "剪辑视频…"
                } else {
                    "裁剪画面…"
                })
                .clicked()
            {
                if let Err(e) = self.open_video_editor(idx) {
                    self.status = e.to_string();
                }
                return;
            }
        }
        if crate::boxes::known(&n) && ui.button("编辑边界框…").clicked() {
            if let Err(e) = self.open_boxes(idx, None) {
                self.status = e.to_string();
            }
            return;
        }
        if let Some(reason) = crate::saved_widgets::conflict(&n, &self.catalog[text(&n["type"])]) {
            ui.colored_label(C::LIGHT_YELLOW, reason);
        }
        if crate::board::partial_catalog(&n, meta) {
            ui.colored_label(C::LIGHT_YELLOW, crate::board::PARTIAL);
        }
        if crate::multiline::json_page(&n) {
            if !n["inputs"][0]["link"].is_null() {
                ui.weak("JSON 正文由上游提供，分镜编辑不可用。");
            } else if ui
                .button("打开分镜编辑…")
                .on_hover_text("编辑角色、场景、出场顺序、对白与版式")
                .clicked()
            {
                if let Err(e) = self.open_story() {
                    self.status = e.to_string();
                }
                return;
            }
        }
        if crate::loop_video::timeline(&n) {
            if timeline_recovery::wired(&n) {
                ui.weak("时间线由上游提供，不能改写本地时段。");
            } else if ui.button("编辑音频时段…").clicked() {
                if let Err(e) = self.open_timing() {
                    self.status = e.to_string();
                }
                return;
            }
        }
        if crate::loop_video::invalid(&n)
            && let Some(action) = timeline_recovery::panel(self, ui, &n)
        {
            let result = match action {
                timeline_recovery::Action::Locate(source) => self.inspect_node(&source),
                timeline_recovery::Action::Repair(choice) => self.recover_timeline(idx, choice),
            };
            if let Err(e) = result {
                self.status = e.to_string();
            }
            return;
        }
        if let Some((hint, warn)) = crate::loop_video::hint(&n, &fields, &n["widgets_values"])
            .or_else(|| crate::h3::hint(&n, &fields, &n["widgets_values"]))
        {
            ui.colored_label(if warn { C::LIGHT_YELLOW } else { BLUE }, hint);
        }
        if let Some(summary) = crate::loop_video::summary(&n, &fields, &n["widgets_values"]) {
            ui.weak(summary);
        }
        if class == crate::loop_video::REF {
            let (labels, orphan) = crate::loop_video::references(&n);
            if orphan > 0 {
                ui.colored_label(
                    C::LIGHT_YELLOW,
                    format!("{orphan} 路伴音缺少同号视频，编码时将忽略。"),
                );
            }
            if !labels.is_empty() {
                ui.weak("按当前接线推算的引用顺序 · 点击复制");
                ui.horizontal_wrapped(|ui| {
                    for label in labels {
                        if ui.small_button(&label).clicked() {
                            ui.ctx().copy_text(label);
                        }
                    }
                });
            }
        }
        let director = crate::director::known(&n);
        if director && ui.button("打开分段导演台").clicked() {
            if let Err(e) = self.action(Action::Director(idx, None)) {
                self.status = e.to_string();
            }
            return;
        }
        if crate::board::invalid_mode(&n) {
            ui.colored_label(C::LIGHT_YELLOW, crate::board::INVALID_MODE);
            ui.weak("仅替换损坏的开关，保留选图列表和种子。可用 Ctrl+Z 撤销。");
            let choice = ui
                .horizontal(|ui| {
                    if ui.button("设为随机模式").clicked() {
                        Some(true)
                    } else if ui.button("设为固定模式").clicked() {
                        Some(false)
                    } else {
                        None
                    }
                })
                .inner;
            if let Some(random) = choice {
                // 直接修改这两个已核对的值，不重排具名表或写回临时预览。
                self.widget = None;
                self.checkpoint();
                let node = &mut self.edit()["nodes"][idx];
                node["widgets_values"][0] = json!(random);
                node["widgets_values_named"]["random_mode"] = json!(random);
                self.status = "已修复图库开关，请核对后另存 · Ctrl+Z 撤销".into();
            }
            return;
        }
        let list_draw = crate::board::draw::requested(&n);
        if list_draw {
            ui.strong("按种子从列表抽取");
            ui.weak("仅 Better-CUI 支持。每次从候选中不重复抽取，不搜索站点。工作流元数据包含全部候选。");
            match crate::board::draw::preview(&n, &self.doc["links"], meta, self.sub.is_none()) {
                Ok(summary) => {
                    ui.colored_label(C::LIGHT_BLUE, summary);
                }
                Err(e) => {
                    ui.colored_label(C::LIGHT_YELLOW, e.to_string());
                }
            }
            if ui.button("关闭列表抽取").clicked() {
                if let Err(e) = self.toggle_board_draw(idx) {
                    self.status = e.to_string();
                }
                return;
            }
        } else if self.reconnect.is_some() && crate::board::mismatch(&n, meta) {
            if let Some(action) = self.offline_board_controls(ui, idx) {
                if let Err(e) = self.apply_offline_board(idx, action) {
                    self.status = e.to_string();
                }
                return;
            }
        } else if crate::board::mismatch(&n, meta) {
            ui.colored_label(C::LIGHT_YELLOW, crate::board::MISMATCH);
            if self.sub.is_none() {
                ui.weak("运行时可临时从搜索页抽取，只用于本批次。也可在下方保存候选列表。");
                if ui.button("搜索抽取候选…").clicked() {
                    match crate::board::conversion::plan(&self.doc, idx, meta) {
                        Ok(_) => self.open_board(idx, crate::board::conversion::SELECTION),
                        Err(e) => self.status = e.to_string(),
                    }
                    return;
                }
                if ui.button("启用列表抽取").clicked() {
                    if let Err(e) = self.toggle_board_draw(idx) {
                        self.status = e.to_string();
                    }
                    return;
                }
            }
            if self.sub.is_none() && ui.button("选图并转为固定版…").clicked() {
                if let Err(e) = self.open_board_conversion(idx) {
                    self.status = e.to_string();
                }
                return;
            }
        }
        if crate::tag_combiner::mismatched(&n, &self.catalog[&class]) {
            ui.colored_label(
                C::LIGHT_YELLOW,
                "检测到其他版本的标签输入。运行时按当前后端转换。",
            );
            if ui
                .button("按当前后端转换标签端口")
                .on_hover_text("整理空槽并保留连线。两组都有线时请先断开其中一组。")
                .clicked()
            {
                if let Err(e) = self.repair_tags(idx) {
                    self.status = e.to_string();
                }
                return;
            }
        }
        let repairs = crate::subgraph::repair::suggestions(&self.doc, &n, &fields);
        if !repairs.is_empty() {
            ui.colored_label(
                C::LIGHT_YELLOW,
                format!("{} 个提升参数的值类型与内部节点不符", repairs.len()),
            );
            let response = ui.button("按内部值修复").on_hover_ui(|ui| {
                ui.label("只修改当前实例，可用 Ctrl+Z 撤销。请核对替换值");
                for suggestion in &repairs {
                    ui.label(format!(
                        "{} → {}",
                        suggestion.name,
                        key(&suggestion.replacement)
                    ));
                }
            });
            if response.clicked() {
                crate::subgraph::repair::apply(&mut n, repairs);
                if let Err(e) = self.apply_widgets(idx, n, &fields) {
                    self.status = e.to_string();
                } else {
                    self.status = "已按内部值修复提升参数，请核对后另存 · Ctrl+Z 撤销".into();
                }
                return;
            }
        }
        let mut s = instance_title(&n, subgraphs(&self.doc))
            .unwrap_or_else(|| title(&n, meta))
            .to_string();
        if ui.text_edit_singleline(&mut s).changed() {
            n["title"] = json!(s);
        }
        ui.horizontal(|ui| {
            if crate::canvas::pinned(&n) {
                ui.colored_label(C::from_rgb(247, 199, 109), "已固定")
                    .on_hover_text("按 P 取消固定");
            }
            for (mode, name) in [(0, "正常"), (2, "禁用"), (4, "旁路")] {
                if ui.selectable_label(n["mode"] == mode, name).clicked() {
                    n["mode"] = json!(mode);
                }
            }
        });
        ui.separator();
        let specs = crate::controls::Specs::read(&n, meta);
        // 没有控件的输出节点可能省略 widgets_values。仅查看属性不应补一个 null。
        let rg = crate::rgseed::known(&n);
        let mut rg_action = None;
        let wl = crate::impact::weilin(&n);
        let easy = crate::controls::easy(&n);
        let manual = easy && !crate::controls::linked(&n);
        let online = self.reconnect.is_none() && self.catalog[crate::controls::EASY].is_object();
        let mut exposure = None;
        let mut repair_preview = None;
        let mut randomize = false;
        let board = class == crate::board::CLASS && crate::board::names(&n).is_some();
        let moss = crate::moss::View::read(&n, meta);
        let connected = extensions::lora_list(&class) && models::completion::linked(&n);
        let mut empty = V::Null;
        let values = n.get_mut("widgets_values").unwrap_or(&mut empty);
        let mut update_inputs = false;
        let mut jump = None;
        let mut pick_board = None;
        let mut toggle_favorite = None;
        let multi = crate::kj::multi(&class);
        let len = values.as_array().map_or(fields.len(), Vec::len);
        let len = if multi || easy || wl || rg {
            len.min(fields.len())
        } else {
            len
        };
        let filter = self.param_filter.test(&s);
        let mut shown = 0;
        let mut editing = None;
        // 借用当前图，与补全菜单的可变状态隔离。编辑完成前只读取源控件。
        let current = graph(&self.doc, self.sub);
        let mut area = egui::ScrollArea::vertical().id_salt(("params", self.sub, idx));
        if reset_scroll {
            area = area.vertical_scroll_offset(0.);
        }
        area.show(ui, |ui| {
                let options=crate::exposures::choices(&current["nodes"][idx],subgraphs(&self.doc));
                let repairs=crate::exposures::repairs(&current["nodes"][idx],subgraphs(&self.doc));
                if !options.is_empty() || !repairs.is_empty(){
                    ui.strong("子图预览");
                    for plan in repairs{
                        if ui.button(format!("修复嵌套预览 #{}",plan.path))
                            .on_hover_text("旧来源已移入下一层。将公开共享定义中的内部预览并重新连接当前实例，可用 Ctrl+Z 一次撤销。").clicked(){
                            repair_preview=Some(plan);
                        }
                    }
                    ui.weak("勾选后，在此实例上显示内部节点的图像。");
                    for item in options{
                        let mut on=item.enabled;
                        if ui.checkbox(&mut on,&item.label).changed(){exposure=Some(item)}
                    }
                    ui.separator();
                }
                if extensions::lora_list(&class) {
                    ui.push_id((self.tabs.id(),self.sub,idx,"loras"), |ui| extensions::editor(ui, values, &fields,&mut self.completion,&self.catalog,connected));
                    return;
                }
                if class == extensions::SHOW {
                    ui.label("连接文本输出后运行，可直接在节点上查看结果。");
                    return;
                }
                if board && let Some(notice) = crate::board::paired_notice(&current["nodes"][idx], meta) {
                    ui.colored_label(C::LIGHT_YELLOW, notice);
                }
                if let Some((hint,warn))=crate::batch_io::hint(&class,&fields,values,list(&current["nodes"][idx]["inputs"])){
                    ui.colored_label(if warn{C::LIGHT_YELLOW}else{BLUE},hint);
                    ui.weak("目录相对于运行 ComfyUI 的主机。");
                }
                if let Some((hint,warn)) = crate::video_sr::hint(&current["nodes"][idx], &fields, values).or_else(||crate::impact::hint(&current["nodes"][idx])) {
                    ui.colored_label(if warn {C::LIGHT_YELLOW} else {BLUE},hint);
                }
                for i in 0..len {
                    if class == "LoadImage" && i == 1 && values[i] == "image" {
                        continue;
                    }
                    let k = fields
                        .get(i)
                        .cloned()
                        .unwrap_or_else(|| format!("参数 {}", i + 1));
                    if wl && k=="temp_str" && crate::impact::hidden(&current["nodes"][idx], &k){
                        crate::impact::tags(ui,&current["nodes"][idx],values);
                        continue;
                    }
                    if director && crate::director::internal(&k){continue;}
                    if i==0 && crate::video_edit::field(&current["nodes"][idx]).is_some(){continue;}
                    if crate::boxes::known(&current["nodes"][idx]) && matches!(k.as_str(),"editor_state"|"last_incoming"){continue;}
                    // 列表抽取保留站点参数，但它们不会参与本次运行。
                    if list_draw && crate::board::draw::inactive_field(&k){continue;}
                    if board && crate::board::internal(&k) {
                        if k=="selection_data" {
                            // 只有显式启用本地抽取才允许为随机节点维护候选。原插件模式仍由后端决定。
                            let fixed=values[0]!=true && !list(&current["nodes"][idx]["inputs"]).iter().any(|p|p["name"]=="random_mode"&&!p["link"].is_null());
                            if ui.add_enabled((fixed||list_draw) && crate::valid_server(&self.base),egui::Button::new(if list_draw{"编辑抽取候选…"}else{"打开图库选图…"}))
                                .on_disabled_hover_text("请配置后端并启用列表抽取，或关闭随机模式及其接线。").clicked(){
                                pick_board=Some(i);
                            }
                            ui.push_id((idx,i),|ui|crate::board::editor(ui,&mut values[i],list_draw));
                        }
                        continue;
                    }
                    if class == extensions::TRIGGER && k == "toggle_trigger_words" {
                        ui.label("触发词");
                        extensions::trigger_editor(ui, values, &fields);
                        continue;
                    }
                    let val = if values.is_object() {
                        &mut values[&k]
                    } else if values.is_array() {
                        &mut values[i]
                    } else {
                        break;
                    };
                    let spec = specs.get(i,&k);
                    let binding = crate::subgraph::bindings::resolve(subgraphs(&self.doc),&current["nodes"][idx], &k, &self.catalog);
                    let (editor_key,spec)=binding.as_ref().map_or((k.as_str(),spec), |b|(b.field,b.spec));
                    if sections::hidden(&current["nodes"][idx],&fields,&k,spec,moss.as_ref()){continue;}
                    // 所有隐藏与专用编辑器判断均先于筛选。原下标还用于编辑器 ID、
                    // 提升参数和已接线的备用值，不能以命中列表中的行号替代。
                    if let Some(pattern)=&filter {
                        let label=binding.as_ref().map_or("", |b| b.label);
                        if !self.param_filter.visible(i) && !pattern.field(&k,label,spec,val)
                            && (editor_key==k || !pattern.field(editor_key,label,spec,val)) {
                            continue;
                        }
                    }
                    let linked = list(&current["nodes"][idx]["inputs"])
                        .iter()
                        .any(|p| !p["link"].is_null() && p["widget"]["name"] == k);
                    ui.push_id((idx, i), |ui| {
                        if linked {
                            ui.small(format!("{k} · 已连接，以下值只在断开后生效"));
                            if let Some(b)=self.geometry.as_ref().and_then(|layout|layout.bindings.get(&(idx,i)))
                                && ui.link(&b.label).on_hover_text(&b.detail).clicked(){
                                jump=Some(b.source);
                            }
                        } else {
                            let (label, hint) = binding.as_ref().map_or_else(
                                || (k.as_str(), k.clone()),
                                |b| (if b.label.is_empty() { k.as_str() } else { b.label }, format!("{k} → {}.{}", b.class, b.field))
                            );
                            if sections::favorites::label(ui,&self.doc,self.sub,idx,&k,label,&hint) {
                                toggle_favorite = Some(k.clone());
                            }
                        }
                        if binding.is_some() && structured::supported(val) {
                            ui.push_id((self.sub,&class,key(&current["nodes"][idx]["id"])), |ui| structured::editor(ui,editor_key,spec,val));
                        } else {
                            sections::editor(ui,&current["nodes"][idx],i,editor_key,spec,val,moss.as_ref());
                        }
                        if class == crate::h3::SOL && k=="dense_blocks" && !linked
                            && let Some(raw)=val.as_str(){
                            crate::h3::preview(ui,raw);
                        }
                        if !linked && crate::multiline::stale(&class,&k,spec,val){
                            ui.colored_label(C::LIGHT_YELLOW,"此选项不在当前后端目录，请核对。");
                        }
                        kj_hint(ui,&class,&k,val);
                        let focused=filter.is_some() && params::editing(ui,editor_key);
                        shown+=1;
                        if focused { editing=Some(i); }
                    });
                    ui.add_space(3.);
                }
                if filter.is_some() && shown == 0 {
                    ui.weak("未找到匹配的普通参数");
                }
                if rg {
                    let node=&current["nodes"][idx];
                    let last=crate::rgseed::last(&self.gallery.seeds,current,node);
                    ui.weak("-1 每次随机，-2 递增，-3 递减。没有上次值时从随机值开始。");
                    ui.horizontal_wrapped(|ui|{
                        for button in crate::rgseed::BUTTONS.into_iter().chain([crate::rgseed::Button::Increment,crate::rgseed::Button::Decrement]){
                            if ui.add_enabled(button.enabled(node,last),egui::Button::new(button.label(last))).clicked(){
                                rg_action=Some(button);
                            }
                        }
                    });
                }
                if manual {
                    randomize=ui.button(crate::controls::button(online)).clicked();
                }
                if multi {
                    update_inputs=ui.button("更新输入端口").on_hover_text("按 inputcount 增删插槽。减少数量会同时移除多余插槽的连线，可用 Ctrl+Z 撤销。").clicked();
                }
            });
        self.param_filter.finish(shown, editing);
        if let Some(plan) = repair_preview {
            match crate::exposures::repair(&self.doc, self.sub, idx, &plan) {
                Ok(updated) => {
                    self.checkpoint();
                    self.doc = updated;
                    self.status = format!("已修复嵌套预览 #{} · Ctrl+Z 撤销", plan.path);
                }
                Err(e) => self.status = e.to_string(),
            }
            return;
        }
        if let Some(item) = exposure {
            match crate::exposures::toggle(&self.doc, self.sub, idx, &item) {
                Ok(updated) => {
                    self.checkpoint();
                    self.edit()["nodes"][idx] = updated;
                }
                Err(e) => self.status = e.to_string(),
            }
            return;
        }
        if &n != before.as_ref().unwrap_or(&self.g()["nodes"][idx])
            && let Err(e) = self.apply_widgets(idx, n, &fields)
        {
            self.status = e.to_string();
            return;
        }
        if let Some(k) = toggle_favorite {
            self.toggle_favorite(idx, &k);
        }
        if let Some(slot) = pick_board {
            self.open_board(idx, slot);
        }
        if let Some(src) = jump {
            self.focus_in_graph(src);
        }
        if let Some(button) = rg_action
            && let Err(e) = self.action(Action::RgSeed(idx, button))
        {
            self.status = e.to_string();
        }
        if randomize && let Err(e) = self.action(Action::ManualSeed(idx, online)) {
            self.status = e.to_string();
        }
        if update_inputs && let Err(e) = self.action(Action::UpdateInputs(idx)) {
            self.status = e.to_string();
        }
    }
    /// 属性面板和画布弹窗共用事务边界。所有可能失败的操作先执行，
    /// 确保失败时不清空重做历史，成功时一次撤销即可恢复参数与所有连线。
    fn apply_widgets(&mut self, idx: usize, node: V, fields: &[String]) -> Result<()> {
        self.apply_widgets_at(self.sub, idx, node, fields)
    }
    /// 收藏可能指向其他定义。事务中的布局、连线和控件联动都必须读写目标图，
    /// 不能临时切换当前实例路径，否则会丢失画布选区并把异步触发词投递到错误节点。
    fn apply_widgets_at(
        &mut self,
        scope: Option<usize>,
        idx: usize,
        mut node: V,
        fields: &[String],
    ) -> Result<()> {
        if node["type"] == crate::primitive::CLASS {
            let mut next = graph(&self.doc, scope).clone();
            crate::primitive::write(&mut next, idx, node, &self.catalog)?;
            self.checkpoint();
            *graph_mut(&mut self.doc, scope) = next;
            crate::switches::after_edit(&mut self.doc, scope);
            return Ok(());
        }
        // 切换模式后新值还处于旧布局，按编辑前的节点识别离线版本。
        let before = &graph(&self.doc, scope)["nodes"][idx];
        let meta = crate::controls::editor_meta(before, &self.catalog);
        models::triggers::changed(before, &mut node)?;
        crate::director::sync(before, &mut node)?;
        crate::vhs::changed(&mut node, meta, before)?;
        let preset_changed = node["type"] == crate::moss::CLASS
            && node["widgets_values"][0] != before["widgets_values"][0];
        crate::moss::refresh(&mut node, meta, preset_changed);
        if crate::dynamic::enabled(meta) {
            let next = crate::dynamic::changed(graph(&self.doc, scope), idx, node, meta, fields)?;
            self.checkpoint();
            *graph_mut(&mut self.doc, scope) = next;
        } else {
            if subgraphs(&self.doc).iter().any(|g| g["id"] == node["type"]) {
                prompt::sync_fields(&mut node, fields);
            } else {
                // VHS 等动态表单会在提交时增删字段，必须重新读取变更后的布局。
                prompt::sync_named(&mut node, meta);
            }
            self.checkpoint();
            graph_mut(&mut self.doc, scope)["nodes"][idx] = node;
        }
        crate::switches::after_edit(&mut self.doc, scope);
        if scope == self.sub {
            self.schedule_triggers(idx);
        }
        Ok(())
    }
    /// 直接点按画布中的控件即可编辑。和属性面板复用同一个控件映射，
    /// 窗口按节点 ID 隔离输入法、临时文本与下拉选项状态。
    fn widget_window(&mut self, ctx: &egui::Context) {
        let Some((idx, j, pos)) = self.widget else {
            return;
        };
        if self.canvas.selected.last() != Some(&idx) {
            self.widget = None;
            return;
        }
        let mut n = self.g()["nodes"][idx].clone();
        let inherited = crate::primitive::meta(self.g(), &n, &self.catalog);
        let meta = inherited
            .as_ref()
            .unwrap_or_else(|| crate::controls::editor_meta(&n, &self.catalog));
        let fields = prompt::editor_names(subgraphs(&self.doc), &n, meta);
        let before = prepare_widgets(&mut n, meta, &fields);
        let k = fields
            .get(j)
            .cloned()
            .unwrap_or_else(|| format!("参数 {}", j + 1));
        // 编辑期间输入也可能被接线。避免把已失效的内联编辑器转成弹窗。
        if list(&n["inputs"]).iter().any(|port| {
            !port["link"].is_null() && (port["widget"]["name"] == k || port["name"] == k)
        }) {
            self.widget = None;
            return;
        }
        let id = egui::Id::unique(("widget", self.tabs.id(), self.sub, idx, j));
        let specs = crate::controls::Specs::read(&n, meta);
        let spec = specs.get(j, &k);
        let binding =
            crate::subgraph::bindings::resolve(subgraphs(&self.doc), &n, &k, &self.catalog);
        let (editor_key, spec) = binding
            .as_ref()
            .map_or((k.as_str(), spec), |b| (b.field, b.spec));
        let class = text(&n["type"]).to_owned();
        let loader = extensions::lora_list(text(&n["type"]));
        let triggers = n["type"] == extensions::TRIGGER && k == "toggle_trigger_words";
        let model = models::target(&n).and_then(|(kind, default)| {
            let choices = models::KINDS[kind].loaders;
            let loader = choices
                .iter()
                .position(|&(class, field)| n["type"] == class && field == k)
                .or(loader.then_some(default))?;
            Some((kind, loader))
        });
        let moss = crate::moss::View::read(&n, meta);
        let mut browse = false;
        let connected = loader && models::completion::linked(&n);
        let values = &mut n["widgets_values"];
        if !values.is_object() && j >= list(values).len() {
            self.widget = None;
            return;
        }
        let mut open = true;
        let mut done = false;
        let derived = crate::director::derived(&self.g()["nodes"][idx], &k);
        let was_list = self.choice_list.opened;
        let window = egui::Window::new(if loader {
            "LoRA 列表"
        } else if triggers {
            "触发词"
        } else if let Some(b) = &binding
            && !b.label.is_empty()
        {
            b.label
        } else {
            &k
        })
        .id(id)
        .open(&mut open)
        .default_width(310.)
        .collapsible(false)
        .fixed_pos(pos + vec2(6., 6.))
        .show(ctx, |ui| {
            if model.is_some() {
                browse = ui
                    .add_enabled(self.reconnect.is_none(), Button::new("从模型库选择…"))
                    .clicked();
            }
            if loader || triggers {
                egui::ScrollArea::vertical()
                    .max_height(440.)
                    .show(ui, |ui| {
                        if loader {
                            extensions::editor(
                                ui,
                                values,
                                &fields,
                                &mut self.completion,
                                &self.catalog,
                                connected,
                            )
                        } else {
                            extensions::trigger_editor(ui, values, &fields)
                        }
                    });
            } else {
                let val = if values.is_object() {
                    &mut values[&k]
                } else {
                    &mut values[j]
                };
                if !moss
                    .as_ref()
                    .is_some_and(|v| crate::moss::editor(ui, v, j, val))
                {
                    if let Some(b) = &binding {
                        ui.weak(format!("{}.{}", b.class, b.field));
                    }
                    if derived {
                        ui.weak(format!("{} · 由时间线或素材决定", key(val)));
                    } else if binding.is_some() && structured::supported(val) {
                        structured::editor(ui, editor_key, spec, val);
                    } else if crate::controls::single(editor_key, spec, val) {
                        done = self.choice_list.show(ui, editor_key, spec, val);
                    } else {
                        edit_widget(ui, editor_key, val, spec);
                    }
                }
                if !self.choice_list.opened && crate::multiline::stale(&class, &k, spec, val) {
                    ui.colored_label(C::LIGHT_YELLOW, "当前后端没有此选项，已保留原值。");
                }
                kj_hint(ui, &class, &k, val);
            }
            done |= ui
                .button(if self.choice_list.opened {
                    "关闭"
                } else {
                    "完成"
                })
                .clicked();
        });
        // 第一次显示由画布单击触发，该次单击不算窗口外点击。
        done |= was_list && window.is_some_and(|w| w.response.clicked_elsewhere());
        if &n != before.as_ref().unwrap_or(&self.g()["nodes"][idx]) {
            if let Err(e) = self.apply_widgets(idx, n, &fields) {
                self.status = e.to_string();
                return;
            }
            ctx.request_repaint();
        }
        if browse && let Some((kind, loader)) = model {
            self.focus_models(kind, loader);
        }
        if !open || done {
            self.widget = None;
        }
    }
    /// 相机移动时背景网格和画布内容同时变化，光栅器可以直接放弃上一帧的行比较。
    pub fn camera(&self) -> (egui::Vec2, f32) {
        (self.canvas.offset, self.canvas.zoom)
    }

    pub fn take_blit(&mut self) -> Option<crate::blit::Blit> {
        if let Some(editor) = &mut self.mask {
            return editor.blit.take();
        }
        if let Some(viewer) = &mut self.jobs.viewer {
            return viewer.gallery.blit.take();
        }
        self.gallery.blit.take()
    }
    // 最小化后系统可能暂停重绘，仍需排空有界通道，否则后台提交会阻塞。
    pub(crate) fn drain_events(&mut self, ctx: &egui::Context) {
        self.poll_library(ctx);
        self.poll_node_stars(ctx);
        self.poll_blueprints(ctx);
        self.tx.begin_drain();
        while let Ok(event) = self.rx.try_recv() {
            self.event(ctx, event);
        }
    }
    /// 双指手势先于鼠标模拟进入画布。编辑器、遮罩和浮层仍独占各自的输入。
    pub(crate) fn gesture_input(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        // 显示比例可能在两次触摸事件之间改变。按住时也要检查空帧，
        // 并处理驱动单独上报的模拟鼠标事件。
        if input.focused
            && !self.canvas.has_contacts()
            && !input.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Touch { .. }
                        | egui::Event::Zoom(_)
                        | egui::Event::WindowFocused(false)
                )
            })
        {
            return;
        }
        let enabled = self.canvas_clipboard(ctx) && !egui::Popup::is_any_open(ctx);
        self.canvas
            .gesture_input(ctx, input, &self.minimap, enabled);
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        self.gallery.blit = None;
        if let Some(viewer) = &mut self.jobs.viewer {
            viewer.gallery.blit = None;
        }
        let ctx = ui.ctx().clone();
        if let Some(receipt) = self.jobs.poll_move(&ctx) {
            self.status = receipt;
        }
        if let Some(receipt) = self.jobs.poll_history_write(&ctx) {
            self.status = receipt;
        }
        if self
            .relink_probe
            .is_some_and(relink_probe::Replay::needs_reverse)
        {
            crate::canvas::release::set_reverse(&ctx, true);
        }
        self.batch_grid_fixture(&ctx);
        self.drain_events(&ctx);
        self.alerts.show(&ctx);
        // 进入专用编辑页后暂停画布快捷键，后台仍处理预览与队列消息。
        if self.video_edit_view(ui) || self.box_view(ui) || self.story_view(ui) {
            return;
        }
        if let Some(mut editor) = self.director.take() {
            self.gallery.hover_video(&ctx, None);
            if self.working() {
                ctx.request_repaint_after(Duration::from_millis(40));
            }
            let idx = editor.idx;
            let online = self.reconnect.is_none()
                && crate::valid_server(&self.base)
                && self.catalog[crate::director::CLASS].is_object();
            editor.poll_reel(&ctx, online.then_some(self.base.as_str()));
            editor.poll_pictures(
                &ctx,
                online.then_some(self.base.as_str()),
                &self.catalog,
                false,
            );
            match editor.show(ui) {
                Some(crate::director::Decision::Cancel) => {}
                Some(crate::director::Decision::Apply) => {
                    let result = editor.apply(&self.g()["nodes"][idx]).and_then(|next| {
                        if let Some(n) = next {
                            self.apply_widgets(idx, n, &crate::director::names())?
                        }
                        Ok(())
                    });
                    if let Err(e) = result {
                        editor.error = e.to_string();
                        self.director = Some(editor);
                    }
                }
                None => self.director = Some(editor),
            }
            return;
        }

        if let Some(editor) = &mut self.mask {
            self.gallery.hover_video(&ctx, None);
            if let Some(action) = editor.show(ui, self.busy, self.reconnect.is_none()) {
                self.mask_action(action);
                ctx.request_repaint();
            }
            if self.working() {
                ctx.request_repaint_after(Duration::from_millis(40));
            }
            return;
        }
        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_owned())
                .collect::<Vec<_>>()
        });
        if !dropped.is_empty() {
            self.open_files(dropped);
        }
        if self.gallery.opened || self.jobs.viewer.is_some() {
            self.gallery.hover_video(&ctx, None);
            if self.working() {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            let server = (!self.busy && self.reconnect.is_none() && !self.base.is_empty())
                .then_some(self.base.as_str());
            let replace = self.selected_loader().map(|n| key(&n["id"]));
            let source = egui::CentralPanel::default()
                .show(ui, |ui| {
                    // 历史结果有独立的视图和接收端。后台运行继续写入原标签的图库，
                    // 不交换 Gallery，避免同号节点、任务回执和迟到的采样帧相互覆盖。
                    if let Some(viewer) = &mut self.jobs.viewer {
                        viewer.show(ui, server, replace.as_deref())
                    } else {
                        self.gallery.show(ui, server, replace.as_deref())
                    }
                })
                .inner;
            if let Some(source) = source {
                use crate::gallery::ViewerAction;
                let result = match source {
                    ViewerAction::Workflow(image) => self.open_preview_graph(&image),
                    ViewerAction::Execution(image) => self.open_png_prompt(&image.path),
                    ViewerAction::Upload(image, destination) => {
                        self.start_preview_input(image, destination)
                    }
                };
                if let Err(e) = result {
                    let target = self
                        .jobs
                        .viewer
                        .as_mut()
                        .map_or(&mut self.gallery, |v| &mut v.gallery);
                    target.notice = format!("{e:#}");
                } else {
                    // 用户显式打开工作流或用作输入后回到相应文档。
                    self.jobs.viewer = None;
                }
                ctx.request_repaint();
            } else if self.jobs.viewer.as_ref().is_some_and(|v| !v.gallery.opened) {
                self.jobs.viewer = None;
                ctx.request_repaint();
            }
            return;
        }
        // 查找弹窗无需加载输入缩略图。批量审计和离线快照没有服务地址，
        // 即便文件中的图片名也存在于目录选项里，也不能发出 /view 请求。
        if self.finder.is_none() && !self.base.is_empty() {
            self.inputs.poll(
                &ctx,
                &self.base,
                graph(&self.doc, self.sub),
                &self.catalog,
                &mut self.gallery,
            );
        }
        // 同一批输入中可能既有提交快捷键又有切页。延后执行的文本命令
        // 必须留在原文档，不能误运行刚切到的工作流。
        let command_owner = self.tabs.id();
        // 确认和取消只交给放置状态机，禁止同时触发工具栏、删除选区或切页。
        let placing_search = self.placing_search();
        if placing_search {
            ui.visuals_mut().disabled_alpha = 1.;
            ui.disable();
        }
        let (save_text, run_text) = if placing_search || self.manage_preferences(&ctx) {
            (None, None)
        } else {
            let commands = self.inline_commands(&ctx);
            self.cancel_placement(&ctx);
            self.shortcuts(&ctx);
            commands
        };
        Panel::top("bar")
            .exact_size(48.)
            .show(ui, |ui| self.toolbar(ui));
        self.tab_bar(ui);
        Panel::bottom("status").exact_size(32.).show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(6.);
                ui.colored_label(C::from_rgb(121, 211, 180), "●  CPU");
                self.problem_menu(ui);
                if self.reconnect.is_some() {
                    ui.colored_label(C::LIGHT_YELLOW, "离线目录").on_hover_text(
                        "当前窗口不会发送任务或读取远程资源。点击连接后端可重新选择服务。",
                    );
                }
                ui.separator();
                ui.label(format!(
                    "{} 节点   {} 连线",
                    list(&self.g()["nodes"]).len(),
                    list(&self.g()["links"]).len()
                ));
                let hand = Canvas::hand_mode(&ctx);
                let zoom = format!("{:.0}%", self.canvas.zoom * 100.);
                ui.menu_button(
                    if hand {
                        format!("手形 · {zoom}")
                    } else {
                        zoom
                    },
                    |ui| {
                        if ui
                            .selectable_label(
                                hand,
                                self.shortcut_panel.label(ActionId::Hand, "手形工具"),
                            )
                            .on_hover_text("拖动平移 · Ctrl 可选中 · 删除等键盘操作仍生效")
                            .clicked()
                        {
                            self.canvas.set_hand_mode(&ctx, true);
                            ui.close();
                        }
                        if ui
                            .selectable_label(
                                !hand,
                                self.shortcut_panel.label(ActionId::Select, "选择工具"),
                            )
                            .clicked()
                        {
                            self.canvas.set_hand_mode(&ctx, false);
                            ui.close();
                        }
                        ui.separator();
                        crate::canvas::links::Style::menu(ui);
                        crate::gallery::Gallery::size_menu(ui);
                        if ui.button("设置…   Ctrl+,").clicked() {
                            self.shortcut_panel.begin_settings(&ctx);
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .selectable_label(
                                self.shortcut_panel.open,
                                self.shortcut_panel.label(ActionId::Panel, "快捷键"),
                            )
                            .clicked()
                        {
                            self.shortcut_panel.toggle();
                            ui.close();
                        }
                        if ui
                            .button(self.shortcut_panel.label(ActionId::Fit, "适应选区或整图"))
                            .clicked()
                        {
                            self.canvas.frame_selection();
                            ui.close();
                        }
                        if ui
                            .button(self.shortcut_panel.label(ActionId::ZoomIn, "放大"))
                            .clicked()
                        {
                            self.canvas.step_zoom(true);
                            ui.close();
                        }
                        if ui
                            .button(self.shortcut_panel.label(ActionId::ZoomOut, "缩小"))
                            .clicked()
                        {
                            self.canvas.step_zoom(false);
                            ui.close();
                        }
                    },
                )
                .response
                .on_hover_text(if hand {
                    self.shortcut_panel
                        .label(ActionId::Select, "返回选择工具 · 删除等键盘操作仍生效")
                } else {
                    self.shortcut_panel.label(ActionId::Hand, "切换手形工具")
                });
                ui.toggle_value(&mut self.minimap.visible, "小地图")
                    .on_hover_text(self.shortcut_panel.label(ActionId::Minimap, "切换小地图"));
                if self.catalog.is_object() {
                    let report = self.report();
                    let count = report.missing.len();
                    let incompatible = report.incompatible;
                    let color = if report.required.is_empty() && incompatible == 0 {
                        C::LIGHT_YELLOW
                    } else {
                        C::LIGHT_RED
                    };
                    if (count > 0 || incompatible > 0)
                        && ui
                            .button(
                                RichText::new(match (count, incompatible) {
                                    (0, _) => format!("版本不兼容 {incompatible} 个"),
                                    (_, 0) => format!("缺失 {count} 种"),
                                    _ => format!("缺失 {count} 种 · 不兼容 {incompatible} 个"),
                                })
                                .color(color),
                            )
                            .on_hover_text("检查整个工作流并定位节点   Ctrl+Shift+F")
                            .clicked()
                    {
                        self.find_missing();
                    }
                }
                if self.sub.is_some() {
                    if ui.button("← 上一级").on_hover_text("Esc").clicked() {
                        self.back();
                    }
                    if self.sub.is_some() {
                        if ui
                            .button("端口")
                            .on_hover_text("编辑共享子图的输入和输出")
                            .clicked()
                        {
                            let _ = self.open_ports(false);
                        }
                        self.scope_label(ui);
                    }
                    if !self.parents.is_empty() && ui.button("主图").clicked() {
                        self.navigate(None);
                    }
                }
                if !subgraphs(&self.doc).is_empty() {
                    self.instance_menu(ui);
                }
                ui.separator();
                if self.inline.is_some() {
                    ui.colored_label(BLUE, "Ctrl+↑/↓ 调权   Esc 完成");
                    ui.separator();
                }
                self.overall_bar(ui);
                if !self.active.is_empty() {
                    self.execution_link(ui);
                }
                ui.add(egui::Label::new(&self.status).truncate())
                    .on_hover_text(&self.status);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.small(&self.base);
                });
            });
        });
        self.shortcut_panel.show(ui);
        self.assets_panel(ui);
        self.node_library_panel(ui);
        self.library_panel(ui);
        if self.models.open {
            let selected = match self.canvas.selected.as_slice() {
                [i] => Some(&graph(&self.doc, self.sub)["nodes"][*i]),
                _ => None,
            };
            let mut choice = None;
            let mut refresh = false;
            Panel::left("models")
                .default_size(334.)
                .min_size(288.)
                .show(ui, |ui| {
                    choice = self.models.show(ui, &self.base, selected, &self.catalog);
                    if selected.is_some_and(|n| {
                        matches!(text(&n["type"]), extensions::TRIGGER | extensions::LOADER | extensions::STACKER | extensions::COMBINER)
                    }) {
                        ui.horizontal(|ui|{
                            refresh=ui.add_enabled(!self.busy,Button::new("同步触发词")).clicked();
                            ui.checkbox(&mut self.auto_triggers,"修改 LoRA 时联动").on_hover_text("编辑加载器时查询当前后端，沿连线更新相连的触发词节点，包括子图。仅本次连接有效。");
                        });
                    }
                });
            if self.models.refresh_catalog && !self.busy {
                self.models.refresh_catalog = false;
                self.start(false);
            }
            if refresh {
                self.sync_triggers(self.canvas.selected[0]);
            }
            if let Some((i, apply)) = choice {
                let at = self.canvas.world(self.canvas.center) - vec2(135., 72.);
                if let Err(e) = self.apply_model(i, apply, at) {
                    self.status = e.to_string();
                }
            }
        }
        if self.jobs.open {
            Panel::right("tasks")
                .default_size(326.)
                .min_size(275.)
                .show(ui, |ui| {
                    let remaining = self.submitting.as_ref().map_or(0, |b| b.remaining);
                    if let Some(action) = self.jobs.show(
                        ui,
                        &self.base,
                        &self.runs,
                        self.busy,
                        remaining,
                        text(&self.doc["id"]),
                    ) {
                        self.job_action(action);
                    }
                });
        }
        if !self.inspector {
            self.sections = Default::default();
            self.param_filter = Default::default();
        }
        if self.inspector {
            Panel::right("details")
                .default_size(290.)
                .min_size(230.)
                .show(ui, |ui| {
                    ui.push_id(self.tabs.id(), |ui| self.inspector(ui));
                });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let viewport = ui.available_rect_before_wrap();
                if placing_search {
                    self.update_placement(&ctx, viewport);
                } else {
                    self.minimap.consume_scroll(ui, viewport);
                }
                let drop = self
                    .models
                    .released(&ctx, viewport)
                    .filter(|(_, pos)| !self.minimap.covers(viewport, *pos));
                let placing = placing_search || self.placing_node();
                let g = graph(&self.doc, self.sub);
                let layout = self.geometry.get_or_insert_with(|| {
                    let mut layout =
                        crate::canvas::Geometry::new(g, &self.catalog, subgraphs(&self.doc))
                            .with_switches(&self.doc)
                            .with_previews(g, &self.canvas, &self.gallery, subgraphs(&self.doc));
                    self.problems.mark(&self.doc, &self.canvas, &mut layout);
                    layout
                });
                // 点击放置可能恰好覆盖已有插槽或控件，禁止这次点击同时触发断线或编辑。
                if placing {
                    ui.visuals_mut().disabled_alpha = 1.;
                    ui.disable();
                }
                self.canvas.pending_link =
                    self.search.as_ref().and_then(picker::Picker::pending_link);
                let actions = self.canvas.show(
                    ui,
                    g,
                    layout,
                    (&self.catalog, self.reconnect.is_none()),
                    &self.gallery,
                    (&self.active, self.progress),
                );
                for action in actions.into_iter().filter(|_| !placing_search) {
                    if let Err(e) = self.action(action) {
                        self.status = e.to_string();
                    }
                }
                self.inline_field(ui);
                // 操作可能已切换作用域并清空布局，不能用旧下标绘制新图。
                if let Some(layout) = self.geometry.as_ref() {
                    self.minimap.show(
                        ui,
                        viewport,
                        &mut self.canvas,
                        graph(&self.doc, self.sub),
                        layout,
                        &self.active,
                    );
                }
                self.place_from_library(ui, viewport);
                self.place_asset(ui, viewport);
                if let Some((idx, pos)) = drop {
                    let at = self.canvas.world(pos);
                    if let Err(e) = self.apply_model(idx, false, at) {
                        self.status = e.to_string();
                    }
                    ctx.request_repaint();
                }
            });
        self.gallery
            .hover_video(&ctx, self.canvas.hover_media.take());
        self.gallery.text_window(&ctx);
        self.search_window(&ctx);
        if let Some(url) = self.canvas.note_link.clone() {
            // 界面中的链接可来自陌生工作流。先显示真实目标，复制和取消均不唤起浏览器。
            let modal = egui::Modal::new(egui::Id::unique("note-link")).show(&ctx, |ui| {
                ui.set_max_width(460.);
                ui.heading("便签里的外部链接");
                ui.add(egui::Label::new(url.as_ref()).wrap().selectable(true));
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("复制地址").clicked() {
                        ctx.copy_text(url.to_string());
                        ui.close();
                    }
                    if ui.button("用浏览器打开").clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab(url.as_ref()));
                        ui.close();
                    }
                    if ui.button("取消").clicked() {
                        ui.close();
                    }
                });
            });
            if modal.should_close() {
                self.canvas.note_link = None;
            }
        }
        self.upgrade_window(&ctx);
        self.locate_window(&ctx);
        self.port_window(&ctx);
        if let Some(mut server) = self.server_edit.take() {
            let mut open = true;
            let mut apply = false;
            egui::Window::new("ComfyUI 后端地址")
                .collapsible(false)
                .open(&mut open)
                .show(&ctx, |ui| {
                    ui.label("运行和上传会发送工作流或素材，请使用可信的 HTTP 或 HTTPS 服务。");
                    ui.add(egui::TextEdit::singleline(&mut server).desired_width(360.));
                    let valid = crate::valid_server(server.trim());
                    if !valid {
                        ui.label("例如 http://127.0.0.1:8188 或 https://example.org/comfy");
                    }
                    apply = ui
                        .add_enabled(valid && !self.working(), Button::new("连接并读取节点目录"))
                        .clicked();
                });
            if apply {
                if let Err(e) = self.connect_to(&server) {
                    self.status = e.to_string();
                }
            } else if open {
                self.server_edit = Some(server);
            }
        }
        self.api_window(&ctx);
        self.mux_window(&ctx);
        self.segments_window(&ctx);
        self.recovery_window(&ctx);
        self.branch_window(&ctx);
        self.timing_window(&ctx);
        self.path_window(&ctx);
        self.preview_window(&ctx);
        self.board_window(&ctx);
        if self.inline.is_none() {
            self.widget_window(&ctx);
        }
        if self.tabs.id() == command_owner {
            if let Some(as_new) = save_text {
                self.save(as_new);
            }
            if let Some(mods) = run_text {
                self.run_shortcut(mods);
            }
        }
        if let Some((idx, mut title)) = self.group_edit.take() {
            let mut open = true;
            let mut apply = false;
            let mut remove = false;
            egui::Window::new("编辑分组")
                .open(&mut open)
                .collapsible(false)
                .show(&ctx, |ui| {
                    ui.text_edit_singleline(&mut title);
                    ui.horizontal(|ui| {
                        apply =
                            ui.button("应用").clicked() || ui.input(|i| i.key_pressed(Key::Enter));
                        remove = ui.button("解散分组 · 保留节点").clicked();
                    });
                });
            if apply || remove {
                if remove {
                    if let Err(e) = self.dissolve_groups(&BTreeSet::from([idx])) {
                        self.status = e.to_string();
                    }
                } else if idx < list(&self.g()["groups"]).len() {
                    self.checkpoint();
                    self.edit()["groups"][idx]["title"] = json!(title);
                }
                ctx.request_repaint();
            } else if open {
                self.group_edit = Some((idx, title));
            }
        }
        self.poll_triggers();
        // 工具栏可能在本帧上半段之后才启动后台工作，确保睡眠前安排唤醒。
        if self.working() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}

/// 仅在旧文件确有新增控件时保留补值后的参照快照。没有实际编辑时，
/// Inspector 和弹窗都不能产生历史条目或让未修改文档出现保存提示。
fn prepare_widgets(n: &mut V, meta: &V, fields: &[String]) -> Option<V> {
    if let std::borrow::Cow::Owned(values) = prompt::effective_values(n, meta, fields) {
        n["widgets_values"] = values;
        Some(n.clone())
    } else {
        None
    }
}

/// 固定版本允许设置一帧，却按帧数减一计算插值。提醒用户，保留文档和其他版本的行为。
fn kj_hint(ui: &mut Ui, class: &str, key: &str, value: &V) {
    if class == "CrossFadeImagesMulti" && key == "transitioning_frames" && value == 1 {
        ui.colored_label(
            C::LIGHT_YELLOW,
            "部分 KJNodes 版本在 1 帧时会除以零，建议使用至少 2 帧。",
        );
    } else if key == "inputcount" && crate::kj::multi(class) {
        ui.weak("改完数量后点击「更新输入端口」。减少端口会移除对应连线，可撤销。");
    }
}

/// 编辑原始 JSON 值，避免种子经过 f64 时丢失 53 位以上的有效位。
fn edit_widget(ui: &mut Ui, k: &str, v: &mut V, spec: &V) {
    let opts = crate::controls::options(k, spec);
    if opts.is_empty() && spec[1]["widgetType"] == "COMFY_BRANCH_SELECTOR" {
        // 没有已接线的分支时保留工作流中的旧选择，禁止在文本框输入不存在的名称。
        ui.weak("请先连接分支输入");
    } else if !opts.is_empty()
        && ["read_only", "disabled", "hidden", "forceInput"]
            .iter()
            .any(|k| spec[1][*k] == true)
    {
        ui.weak(key(v));
    } else if !opts.is_empty() {
        egui::ComboBox::from_id_salt("options")
            // 搜索框也在弹层内，点击输入框不能触发默认的点击即关闭。
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(ui.available_width())
            .selected_text(key(v))
            .show_ui(ui, |ui| {
                // 大目录只排版当前可见行。筛选保留原始 JSON 类型，避免把数字枚举写成字符串。
                let id = ui.scope_id().with("option_filter");
                let mut select = |ui: &mut Ui, entry: &V| {
                    let o = crate::dynamic::choice(spec, entry);
                    if ui.selectable_label(o == v, key(o)).clicked() {
                        *v = o.clone();
                        ui.data_mut(|d| d.remove::<String>(id));
                        ui.close();
                    }
                };
                if opts.len() <= 24 {
                    for entry in opts {
                        select(ui, entry);
                    }
                } else {
                    let mut query = ui
                        .data_mut(|d| d.get_temp::<String>(id))
                        .unwrap_or_default();
                    if ui
                        .add(egui::TextEdit::singleline(&mut query).hint_text("搜索选项…"))
                        .changed()
                    {
                        ui.data_mut(|d| d.insert_temp(id, query.clone()));
                    }
                    let needle = query.trim().to_lowercase();
                    // 未搜索时直接在原切片上滑动，避免为整个目录创建索引。
                    let hits = (!needle.is_empty()).then(|| {
                        opts.iter()
                            .enumerate()
                            .filter_map(|(i, entry)| {
                                let value = crate::dynamic::choice(spec, entry);
                                let matches = value
                                    .as_str()
                                    .map_or_else(|| value.to_string(), str::to_lowercase)
                                    .contains(&needle);
                                matches.then_some(i)
                            })
                            .collect::<Vec<_>>()
                    });
                    let count = hits.as_ref().map_or(opts.len(), Vec::len);
                    if count == 0 {
                        ui.weak("没有匹配项");
                    }
                    let height = ui.spacing().interact_size.y;
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    egui::ScrollArea::vertical().max_height(190.).show_rows(
                        ui,
                        height,
                        count,
                        |ui, range| {
                            for i in range {
                                select(ui, &opts[hits.as_ref().map_or(i, |indices| indices[i])]);
                            }
                        },
                    );
                }
            });
    } else if k == "color"
        && let Some(x) = v.as_u64()
    {
        let mut rgb = [(x >> 16) as u8, (x >> 8) as u8, x as u8];
        if ui.color_edit_button_srgb(&mut rgb).changed() {
            *v = json!(u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]));
        }
    } else if let Some(x) = v.as_bool() {
        let mut flag = x;
        if ui
            .checkbox(&mut flag, if x { "true" } else { "false" })
            .changed()
        {
            *v = json!(flag);
        }
    } else if let Some(x) = v.as_str() {
        let mut s = x.to_string();
        // 缩小后使用的浮窗和属性面板共用画布内的权重步长及选区规则。
        let id = ui.scope_id().with(("string", k));
        let weighted =
            !crate::multiline::structured(k) && inline::weight_keys(ui.ctx(), id, &mut s);
        if ui
            .add(
                egui::TextEdit::multiline(&mut s)
                    .id(id)
                    .desired_rows(
                        if x.len() > 80
                            || k == "text"
                            || k.starts_with("prompt_")
                            || spec[1]["multiline"] == true
                        {
                            7
                        } else {
                            1
                        },
                    )
                    .desired_width(f32::INFINITY),
            )
            .changed()
            || weighted
        {
            *v = json!(s);
        }
    } else if v.is_number() {
        if let (Some(min), Some(max)) = (spec[1].get("min"), spec[1].get("max")) {
            ui.weak(format!("{}   {} … {}", text(&spec[0]), key(min), key(max)));
        }
        crate::canvas::numbers::edit(ui, v, spec);
    } else {
        ui.label(v.to_string());
    }
}

#[cfg(test)]
mod assist_tests;
#[cfg(test)]
mod batch_tests;
#[cfg(test)]
mod moss_tests;
#[cfg(test)]
mod save_tests;
#[cfg(test)]
mod switch_tests;
#[cfg(test)]
#[path = "ui_tests.rs"]
mod tests;
#[cfg(test)]
mod video_sr_tests;

#[cfg(test)]
mod impact_tests;

#[cfg(test)]
mod boundary_tests;
#[cfg(test)]
mod h3_tests;
#[cfg(test)]
mod loop_video_tests;
#[cfg(test)]
mod mmaudio_tests;

#[cfg(test)]
mod tabs_tests;

#[cfg(test)]
mod partial_tests;

#[cfg(test)]
mod upgrade_tests;

#[cfg(test)]
mod exposure_tests;

#[cfg(test)]
mod binding_tests;
#[cfg(test)]
mod board_tests;

#[cfg(test)]
mod trigger_tests;
