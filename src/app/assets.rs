//! 素材侧栏。按后端功能声明切换独立索引和传统任务列表，翻页过程中固定协议。
//! 只读浏览时绝不恢复工作流或提交任务。双击或点击「查看」时再由 CPU 查看器打开原件。
use super::*;
use crate::gallery::history::{Asset, History};

mod index;
mod placement;
mod search;
mod selection;
use search::{Order, Period};

const PAGE: usize = 200;
#[derive(Clone)]
enum Cursor {
    Jobs(usize),
    Index(String),
}

struct Item {
    id: String,
    asset: Asset,
    count: u64,
    meta: search::Meta,
    loader: Option<String>,
    output_path: Option<placement::OutputPath>,
    // 索引模式按任务归为一张卡，保留每个文件，点击时无需再读取历史。
    indexed: Vec<index::Member>,
}
impl Item {
    fn new(id: String, asset: Asset, count: u64) -> Self {
        Self {
            id,
            asset,
            count,
            meta: search::Meta::default(),
            loader: None,
            output_path: None,
            indexed: Vec::new(),
        }
    }

    fn input(base: &str, raw: &str, index: usize) -> Option<Self> {
        // 服务在文件名后面写目录注解。注解不授权读取 output 或 temp。
        let name = raw.trim_end();
        let name = match name.rsplit_once('[') {
            Some((name, tag))
                if matches!(
                    tag.to_ascii_lowercase().as_str(),
                    "input]" | "output]" | "temp]"
                ) =>
            {
                name.trim_end()
            }
            _ => name,
        };
        if name.is_empty() || name.contains(['/', '\\', ':', '\0']) || name.starts_with('.') {
            return None;
        }
        let desc = json!({"type":"input","filename":name,"subfolder":""});
        let mut item = Self::new(
            format!("input-{index}"),
            Asset::read(base, "导入", &desc)?,
            1,
        );
        // 传统目录没有文件时间，与原版一样把读取列表的时间用作创建时间。
        item.meta.created = jiff::Timestamp::now().as_millisecond();
        item.loader = placement::safe_input(name).then(|| name.into());
        Some(item)
    }

    fn output(base: &str, job: &V) -> Option<Self> {
        let id = text(&job["id"]);
        if job["status"] != "completed" || !backend::valid_id(id) {
            return None;
        }
        let desc = &job["preview_output"];
        let count = job["previewable_outputs_count"]
            .as_u64()
            .or_else(|| job["outputs_count"].as_u64())
            .unwrap_or(1);
        let mut item = Self::new(
            id.to_owned(),
            Asset::read(base, &key(&desc["nodeId"]), desc)?,
            count,
        );
        item.meta = search::Meta::job(job);
        item.output_path = placement::OutputPath::read(desc);
        Some(item)
    }
}

struct Page {
    items: Vec<Item>,
    next: Option<Cursor>,
}
fn read(
    base: &str,
    owner: &library::Profile,
    inputs: bool,
    cursor: Option<Cursor>,
) -> Result<Page> {
    let offset = match cursor {
        Some(Cursor::Index(after)) => return index::fetch(base, owner, inputs, Some(&after)),
        Some(Cursor::Jobs(offset)) => offset,
        None if index::enabled(base, owner)? => return index::fetch(base, owner, inputs, None),
        None => 0,
    };
    let path = if inputs {
        "/internal/files/input".to_owned()
    } else {
        format!("/api/jobs?status=completed,failed,cancelled&limit={PAGE}&offset={offset}")
    };
    let body: V = owner
        .scope(backend::http().get(format!("{base}{path}")))
        .call()?
        .body_mut()
        .with_config()
        .limit(32 << 20)
        .read_json()?;
    if inputs {
        let items = body
            .as_array()
            .context("无法识别导入列表")?
            .iter()
            .enumerate()
            .filter_map(|(i, v)| Item::input(base, v.as_str()?, i))
            .collect();
        return Ok(Page { items, next: None });
    }
    let jobs = body["jobs"].as_array().context("无法识别任务列表")?;
    // 偏移按原始页推进，包括失败、取消和没有可显示文件的任务。
    let end = offset + jobs.len();
    let more = jobs.len() == PAGE
        && body["pagination"]["total"]
            .as_u64()
            .is_none_or(|t| t > end as u64);
    Ok(Page {
        items: jobs.iter().filter_map(|j| Item::output(base, j)).collect(),
        next: more.then_some(Cursor::Jobs(end)),
    })
}

#[derive(Default)]
pub(super) struct Shelf {
    inputs: bool,
    owner: String,
    items: Vec<Item>,
    ids: BTreeSet<String>,
    groups: BTreeMap<String, usize>,
    cursors: BTreeSet<String>,
    view: Vec<usize>,
    selection: selection::Selection,
    query: String,
    kind: u8,
    period: Period,
    order: Order,
    search_due: Option<std::time::Instant>,
    next: Option<Cursor>,
    pending: Option<Receiver<Result<Page>>>,
    drag: Option<placement::Drag>,
    placement: Option<placement::Pending>,
    error: String,
    thumbs: jobs::Thumbs,
}

impl Shelf {
    fn request(&mut self, base: &str, profile: &library::Profile, cursor: Option<Cursor>) {
        if cursor.is_none() {
            self.drag = None;
            self.placement = None;
            self.items.clear();
            self.view.clear();
            self.selection = Default::default();
            self.ids.clear();
            self.groups.clear();
            self.cursors.clear();
            self.next = None;
            self.thumbs = Default::default();
        }
        self.owner = profile.id.clone();
        self.error.clear();
        let (tx, rx) = mpsc::channel();
        // 每个请求只拥有自己的接收端。切页、刷新、切换账号、关闭侧栏都抛弃旧结果。
        self.pending = Some(rx);
        let base = base.to_owned();
        let inputs = self.inputs;
        let profile = profile.clone();
        std::thread::spawn(move || {
            let _ = tx.send(read(&base, &profile, inputs, cursor));
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.pending.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(page)) => {
                self.next = page.next.filter(|cursor| match cursor {
                    Cursor::Jobs(_) => true,
                    Cursor::Index(after) => self.cursors.insert(after.clone()),
                });
                self.merge(page.items);
                self.filter();
            }
            Ok(Err(e)) => self.error = format!("读取素材失败 · {e:#}"),
            Err(mpsc::TryRecvError::Empty) => {
                self.pending = Some(rx);
                ctx.request_repaint_after(Duration::from_millis(40));
            }
            Err(_) => self.error = "素材请求已停止".into(),
        }
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        base: &str,
        profile: &library::Profile,
        viewer: &mut Option<Box<History>>,
    ) -> bool {
        self.poll(ui.ctx());
        let mut keep = true;
        ui.horizontal(|ui| {
            ui.heading("素材");
            if ui.button("刷新").clicked() {
                self.request(base, profile, None);
            }
            if ui.button("关闭").clicked() {
                keep = false;
            }
        });
        ui.horizontal(|ui| {
            for (flag, label) in [(false, "生成"), (true, "导入")] {
                if ui.selectable_label(self.inputs == flag, label).clicked() && self.inputs != flag
                {
                    self.inputs = flag;
                    self.query.clear();
                    self.search_due = None;
                    if flag && matches!(self.order, Order::Longest | Order::Fastest) {
                        self.order = Order::Newest;
                    }
                    self.request(base, profile, None);
                }
            }
        });
        self.search_controls(ui);
        if !self.error.is_empty() {
            ui.colored_label(C::LIGHT_RED, &self.error);
        }
        ui.horizontal(|ui| {
            if self.selection.selected.is_empty() {
                ui.label(format!("{} / {} 项", self.view.len(), self.items.len()));
            } else {
                ui.label(format!(
                    "已选 {} / {}",
                    self.selection.selected.len(),
                    self.view.len()
                ));
            }
            if self.pending.is_some() {
                ui.spinner();
            } else if let Some(cursor) = &self.next
                && ui.button("加载更多").clicked()
            {
                self.request(base, profile, Some(cursor.clone()));
            }
        });
        ui.separator();
        let columns = ((ui.available_width() / 138.) as usize).clamp(1, 6);
        let width =
            (ui.available_width() - ui.spacing().item_spacing.x * (columns - 1) as f32 - 10.)
                / columns as f32;
        // 只记录可见卡片，框选不触发屏幕外素材的请求。右侧留给滚动条。
        let mut area = ui.available_rect_before_wrap();
        area.max.x = (area.max.x - 10.).max(area.min.x);
        let mut cards = Vec::new();
        egui::ScrollArea::vertical()
            .id_salt((
                "asset-list",
                self.inputs,
                self.kind,
                self.period,
                self.order,
            ))
            .show_rows(ui, 116., self.view.len().div_ceil(columns), |ui, rows| {
                let visible = &self.view[(rows.start * columns).min(self.view.len())
                    ..(rows.end * columns).min(self.view.len())];
                self.thumbs.poll_visible(
                    ui.ctx(),
                    &self.owner,
                    visible
                        .iter()
                        .map(|&i| &self.items[i].asset)
                        .filter(|a| a.still())
                        .map(|a| a.url.as_str()),
                );
                for row in visible.chunks(columns) {
                    ui.horizontal(|ui| {
                        for &index in row {
                            let item = &self.items[index];
                            let asset = &item.asset;
                            let (rect, response) = ui.allocate_exact_size(
                                vec2(width, 116.),
                                egui::Sense::click_and_drag(),
                            );
                            cards.push((index,rect));
                            if self.placement.is_none() && self.selection.can_drag(ui)
                                && response.drag_started_by(egui::PointerButton::Primary)
                                && !asset.textual()
                            {
                                self.drag = Some(placement::Drag::new(item, self.inputs));
                            }
                            let painter = ui.painter();
                            painter.rect_filled(
                                rect,
                                5.,
                                if response.hovered() {
                                    C::from_rgb(51, 74, 102)
                                } else {
                                    C::from_rgb(31, 34, 40)
                                },
                            );
                            let center = rect.center() - vec2(0., 10.);
                            if let Some(tex) = self.thumbs.texture(&asset.url) {
                                let size = tex.resolution_vec2();
                                let scaled = size * ((width - 6.) / size.x).min(88. / size.y);
                                painter.image(
                                    tex.id(),
                                    egui::Rect::from_center_size(center, scaled),
                                    egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                                    C::WHITE,
                                );
                            } else {
                                let label = if asset.textual() {
                                    "文本"
                                } else if asset.still() {
                                    "图片"
                                } else {
                                    "▶ 音视频"
                                };
                                painter.text(
                                    center,
                                    egui::Align2::CENTER_CENTER,
                                    label,
                                    egui::FontId::proportional(16.),
                                    C::LIGHT_GRAY,
                                );
                            }
                            if item.count > 1 {
                                let badge = egui::Rect::from_min_size(
                                    rect.min + vec2(4., 4.),
                                    vec2(42., 20.),
                                );
                                painter.rect_filled(badge, 3., C::from_black_alpha(190));
                                painter.text(
                                    badge.center(),
                                    egui::Align2::CENTER_CENTER,
                                    format!("×{}", item.count),
                                    egui::FontId::proportional(13.),
                                    C::WHITE,
                                );
                            }
                            let name: String = item.label().chars().take(50).collect();
                            painter.with_clip_rect(rect.shrink(3.)).text(
                                rect.left_bottom() + vec2(5., -12.),
                                egui::Align2::LEFT_CENTER,
                                name,
                                egui::FontId::proportional(12.),
                                C::WHITE,
                            );
                            let response = response.on_hover_ui(|ui| {
                                ui.label(item.label());
                                ui.label("单击选择，双击查看。Ctrl 切换选择，Shift 连选。");
                                if !asset.textual() {
                                    if self.inputs {
                                        ui.label("拖到空白处优先打开内嵌工作流，否则使用已有输入。拖到同类加载器可替换文件。");
                                    } else {
                                        ui.label("拖到空白处优先打开内嵌工作流，已有图片和视频加载器优先引用已确认的输出路径。其他情况复制原件到 input。");
                                        ui.label("取消或撤销不会删除已上传的文件。");
                                    }
                                }
                            });
                            if self.selection.card(ui,&response,&self.view,index) {
                                *viewer = Some(Box::new(if item.indexed.is_empty() {
                                    History::request(base, &item.id, asset.clone(), item.count > 1)
                                } else {
                                    History::indexed(
                                        ui.ctx(),
                                        &item.id,
                                        asset.clone(),
                                        item.indexed.iter().map(|f| f.asset.clone()).collect(),
                                    )
                                }));
                            }
                        }
                    });
                }
            });
        self.selection.region(ui, area, &cards, &self.view);
        keep
    }
}

impl App {
    pub(super) fn toggle_assets(&mut self) {
        if self.assets.take().is_some() || self.block_offline() {
            return;
        }
        self.library.hide();
        self.models.cancel_drag();
        self.models.open = false;
        self.node_library.hide();
        let mut shelf = Shelf::default();
        shelf.request(&self.base, &self.library.profile, None);
        self.assets = Some(shelf);
    }

    pub(super) fn assets_panel(&mut self, ui: &mut Ui) {
        let Some(mut shelf) = self.assets.take() else {
            return;
        };
        if self.models.open
            || self.node_library.open
            || self.library.open
            || self.reconnect.is_some()
            || shelf.owner != self.library.profile.id
        {
            return;
        }
        let response = Panel::left("asset-browser")
            .default_size(318.)
            .min_size(240.)
            .show(ui, |ui| {
                shelf.show(ui, &self.base, &self.library.profile, &mut self.jobs.viewer)
            });
        if response.inner {
            shelf.selection.panel = Some(response.response.rect);
            self.assets = Some(shelf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{gesture, text_control, tick};
    use super::*;
    use egui::{Context, Event as Input};

    fn keypress(ctx: &Context, a: &mut App, key: Key) {
        for pressed in [true, false] {
            tick(
                ctx,
                a,
                vec![Input::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Default::default(),
                }],
            );
        }
    }

    #[test]
    fn only_asset_descriptors_from_this_server() -> Result<()> {
        let base = "http://localhost:8188";
        for invalid in [
            "../private.png",
            "..\\x.png",
            "C:a.png",
            "/a.jpg",
            "hidden",
            ".hidden.png",
        ] {
            assert!(Item::input(base, invalid, 0).is_none());
        }
        let input = Item::input(base, "猫 #1.png [output]", 0).unwrap();
        let url = url::Url::parse(&input.asset.url)?;
        let query: BTreeMap<_, _> = url.query_pairs().collect();
        assert_eq!(query["type"], "input");
        assert_eq!(query["filename"], "猫 #1.png");
        let mut job = json!({"id":"job1","create_time":1,"preview_output":{"filename":"last.png","type":"temp",
            "nodeId":"9","url":"https://invalid.example"},"status":"failed","outputs_count":4});
        assert!(Item::output(base, &job).is_none());
        job["status"] = json!("completed");
        let output = Item::output(base, &job).unwrap();
        assert!(output.asset.url.starts_with("http://localhost:8188/view?") && output.count == 4);
        let mut shelf = Shelf {
            items: vec![input, output],
            order: Order::Oldest,
            ..Default::default()
        };
        shelf.filter();
        assert_eq!(shelf.view, [1, 0]);
        shelf.query = "猫 #1.PNG".to_owned();
        shelf.filter();
        assert_eq!(shelf.view, [0]);
        shelf.kind = 2;
        shelf.filter();
        assert!(shelf.view.is_empty());
        Ok(())
    }

    #[test]
    fn offline_asset_key_does_not_open_or_change_graph() -> Result<()> {
        let mut a = App::new(parse(crate::SAMPLE)?, None, String::new());
        a.reconnect = Some("http://localhost:8188".into());
        let ctx = Context::default();
        let original = a.doc.clone();
        tick(&ctx, &mut a, vec![]);
        keypress(&ctx, &mut a, Key::A);
        assert!(a.assets.is_none() && a.status.contains("离线节点目录"));
        assert!(a.doc == original && a.undo.is_empty());
        Ok(())
    }

    #[track_caller]
    fn wait(ctx: &Context, a: &mut App, ready: impl Fn(&App) -> bool) -> Result<()> {
        let caller = std::panic::Location::caller();
        let start = std::time::Instant::now();
        loop {
            tick(ctx, a, vec![]);
            if let Some(s) = &a.assets {
                ensure!(s.error.is_empty(), "{}", s.error);
            }
            if ready(a) {
                return Ok(());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "等待素材视图超时 {caller} · 页 {:?} · 查看器 {:?} · {}",
                a.assets.as_ref().map(|s| (
                    s.inputs,
                    s.items.len(),
                    s.view.len(),
                    s.pending.is_some(),
                    s.next.is_some()
                )),
                a.jobs
                    .viewer
                    .as_ref()
                    .and_then(|v| v.gallery.test_opened().map(|(g, i)| (
                        i,
                        v.gallery.nodes[g][i].still().map(|s| s.pixels.resolution())
                    ))),
                a.status
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    #[ignore = "由 scripts/compat/assets_live.py 提供合成文件"]
    fn local_asset_browser() -> Result<()> {
        let base = std::env::var("BETTER_CUI_ASSETS_TEST")?;
        ensure!(base == "http://127.0.0.1:18236");
        let mut a = App::new(parse(crate::SAMPLE)?, None, base);
        let ctx = Context::default();
        let doc = a.doc.clone();
        for _ in 0..3 {
            tick(&ctx, &mut a, vec![]);
        }
        keypress(&ctx, &mut a, Key::A);
        for (label, count, size, rgb) in [
            ("card_00001_", 1, [128, 80], [32, 192, 128]),
            ("样片 A.png", 2, [96, 64], [226, 76, 54]),
            ("blue.png", 2, [64, 96], [37, 99, 235]),
        ] {
            if label.starts_with("样片") {
                let p = text_control(&ctx, &mut a, "导入", 0.);
                gesture(&ctx, &mut a, p, p);
            }
            wait(&ctx, &mut a, |app| {
                app.assets.as_ref().is_some_and(|s| {
                    s.items.len() == count
                        && s.items
                            .iter()
                            .all(|item| s.thumbs.texture(&item.asset.url).is_some())
                })
            })?;
            let point = text_control(&ctx, &mut a, label, 0.);
            gesture(&ctx, &mut a, point, point);
            ensure!(
                a.jobs.viewer.is_none()
                    && a.assets
                        .as_ref()
                        .is_some_and(|s| s.selection.selected.len() == 1)
            );
            gesture(&ctx, &mut a, point, point);
            wait(&ctx, &mut a, |app| {
                app.jobs.viewer.as_ref().is_some_and(|v| {
                    v.gallery
                        .nodes
                        .values()
                        .flatten()
                        .any(|f| f.original.is_some())
                })
            })?;
            let frame = a
                .jobs
                .viewer
                .as_ref()
                .unwrap()
                .gallery
                .nodes
                .values()
                .flatten()
                .next()
                .unwrap();
            let image = frame.still().unwrap();
            ensure!(
                image.pixels.resolution() == size
                    && image
                        .pixels
                        .pixels()
                        .iter()
                        .all(|p| p.to_array()[..3] == rgb)
            );
            keypress(&ctx, &mut a, Key::Escape);
            ensure!(a.jobs.viewer.is_none() && a.assets.is_some());
        }
        // 普通输入使用原文件名，首次请求目录后才允许创建。再拖不同卡片到
        // 同一节点时只替换一个控件，原图和两次撤销后的图必须相同。
        let target = a.canvas.viewport.left_top() + vec2(65., 70.);
        for (label, offset) in [("样片 A.png", 0.), ("blue.png", 12.)] {
            let p = text_control(&ctx, &mut a, label, 0.);
            gesture(&ctx, &mut a, p, target + vec2(offset, offset));
            wait(&ctx, &mut a, |app| {
                app.assets.as_ref().is_some_and(|s| s.placement.is_none())
            })?;
            ensure!(
                list(&a.doc["nodes"]).len() == list(&doc["nodes"]).len() + 1
                    && a.doc["nodes"].as_array().unwrap().last().unwrap()["widgets_values"][0]
                        == label,
                "拖放失败 · {}",
                a.status
            );
        }
        a.history(false);
        a.history(false);
        ensure!(a.doc == doc && a.undo.is_empty());
        let p = text_control(&ctx, &mut a, "生成", 0.);
        gesture(&ctx, &mut a, p, p);
        wait(&ctx, &mut a, |app| {
            app.assets.as_ref().is_some_and(|s| s.items.len() == 1)
        })?;
        let p = text_control(&ctx, &mut a, "card_00001_", 0.);
        let old_tab = a.tabs.id();
        gesture(&ctx, &mut a, p, target);
        wait(&ctx, &mut a, |app| {
            app.assets.as_ref().is_some_and(|s| s.placement.is_none())
        })?;
        ensure!(
            a.tabs.id() != old_tab && list(&a.doc["nodes"]).len() == 2,
            "原件未打开新标签 · {}",
            a.status
        );
        keypress(&ctx, &mut a, Key::A);
        ensure!(a.assets.is_none() && a.undo.is_empty());
        println!("assets_live inputs=2 outputs=1 preview=ok");
        Ok(())
    }

    /// 脚本先验证原来的读操作和样本完整性，再为本用例单独生成无嵌入图的输出。
    /// 用真实指针按名称拖动卡片，不能直接调用节点创建函数绕过上传路径。
    #[test]
    #[ignore = "由 scripts/compat/assets_live.py --reuse 启动隔离后端，拖放会复制输出到 input"]
    fn reuse_asset_outputs() -> Result<()> {
        let base = std::env::var("BETTER_CUI_ASSETS_TEST")?;
        ensure!(base == "http://127.0.0.1:18236");
        let export = std::env::var("BETTER_CUI_ASSETS_EXPORT")?;
        let mut a = App::new(
            json!({"nodes":[], "links":[], "version":0.4}),
            None,
            base.clone(),
        );
        let ctx = Context::default();
        let doc = a.doc.clone();
        let original_tab = a.tabs.id();
        for _ in 0..3 {
            tick(&ctx, &mut a, vec![]);
        }
        keypress(&ctx, &mut a, Key::A);
        wait(&ctx, &mut a, |app| {
            app.assets
                .as_ref()
                .is_some_and(|s| s.items.len() == 4 && s.pending.is_none())
        })?;
        let target = a.canvas.viewport.left_top() + vec2(125., 135.);
        let drag = |a: &mut App, label: &str, point: Pos2| -> Result<()> {
            let mut p = text_control(&ctx, a, label, 0.);
            if a.assets.as_ref().is_some_and(|s| s.inputs) {
                // UUID 的文本中心可能越过首张卡片右边界，使用实际裁剪区内的起点。
                p.x = 68.;
            }
            gesture(&ctx, a, p, point);
            wait(&ctx, a, |app| {
                app.assets.as_ref().is_some_and(|s| s.placement.is_none())
            })?;
            tick(&ctx, a, vec![]);
            println!("assets_reuse drag={label} status={}", a.status);
            Ok(())
        };
        let mut records = Vec::new();
        let placed = |a: &App, class: &str| -> Result<String> {
            let nodes = list(&a.doc["nodes"]);
            ensure!(
                a.tabs.id() == original_tab && nodes.len() == 1 && nodes[0]["type"] == class,
                "未放入 {class} · {}",
                a.status
            );
            let file = crate::upload::input_name(&nodes[0]);
            ensure!(!file.is_empty());
            let api = prompt::export_graph(&a.doc, &a.catalog)?;
            let loader = api
                .as_object()
                .and_then(|obj| obj.values().next())
                .context("空执行图")?;
            let field = crate::upload::media_field(class).unwrap_or("image");
            ensure!(
                loader["class_type"] == class && loader["inputs"][field] == file,
                "执行图与当前控件不符"
            );
            Ok(file.to_owned())
        };
        drag(&mut a, "plain_00001_", target)?;
        records.push(placed(&a, "LoadImage")?);
        let before = a.doc.clone();
        let on_node = target + vec2(12., 12.);
        // 音频放到图片节点须在上传前被拒绝。稍后会正确拖入同一文件，因此必须
        // 此时立即检查目录，防止后端的同内容去重掩盖过早的上传。
        let inputs = || -> Result<V> {
            Ok(backend::http()
                .get(format!("{base}/internal/files/input"))
                .call()?
                .body_mut()
                .read_json()?)
        };
        let files = inputs()?;
        drag(&mut a, "silent_00001", on_node)?;
        ensure!(
            a.doc == before && inputs()? == files && a.tabs.id() == original_tab,
            "错节点不应写入"
        );
        // 第一轮保留提示词的原始色卡拖到同类节点上，须替换文件而不打开新标签。
        drag(&mut a, "card_00001_", on_node)?;
        records.push(placed(&a, "LoadImage")?);
        ensure!(
            records[1] == "gallery/card_00001_.png [output]" && inputs()? == files,
            "应直接引用原图"
        );
        let input_card = "embedded-card.png";
        a.history(false);
        ensure!(a.doc == before);
        a.history(false);
        ensure!(a.doc == doc && a.undo.is_empty());
        for (label, class) in [("silent_00001", "LoadAudio"), ("clip_00001_", "LoadVideo")] {
            drag(&mut a, label, target)?;
            records.push(placed(&a, class)?);
            if class == "LoadVideo" {
                let prior = inputs()?;
                drag(&mut a, label, on_node)?;
                records.push(placed(&a, class)?);
                ensure!(records[4] == "gallery/clip_00001_.mp4 [output]" && inputs()? == prior);
                a.history(false);
                ensure!(placed(&a, class)? == records[3]);
            }
            a.history(false);
            ensure!(a.doc == doc && a.undo.is_empty());
        }
        // 隔离服务在 input 提供的原始 PNG 自带提示词。拖到空白时应在新标签打开图，
        // 不重复上传，即使加载器目录还没刷新也与生成页的文件名无关。
        let inputs_before = inputs()?;
        let p = text_control(&ctx, &mut a, "导入", 0.);
        gesture(&ctx, &mut a, p, p);
        wait(&ctx, &mut a, |app| {
            app.assets
                .as_ref()
                .is_some_and(|s| s.inputs && s.items.len() == 6)
        })?;
        let shelf = a.assets.as_mut().unwrap();
        // 搜索框也绘制查询词。用不含扩展名的查询，使完整标签只命中实际卡片。
        shelf.query = "embedded-card".into();
        shelf.filter();
        ensure!(shelf.view.len() == 1 && shelf.items[shelf.view[0]].asset.name == input_card);
        drag(&mut a, input_card, target)?;
        ensure!(
            a.tabs.id() != original_tab
                && list(&a.doc["nodes"]).len() == 2
                && inputs()? == inputs_before,
            "未打开导入的工作流 · {}",
            a.status
        );
        serde_json::to_writer(std::fs::File::create_new(export)?, &records)?;
        println!("assets_reuse copied=3 references=2 rejected=1 input_graph=ok undo=ok");
        Ok(())
    }

    // 检查独立索引创建的查看器。缩略图始终是占位对象，只有收到原件后才取像素。
    fn preview(ctx: &Context, a: &mut App, size: [usize; 2], rgb: [u8; 3]) -> Result<()> {
        println!("assets_viewer expected={size:?}");
        wait(ctx, a, |app| {
            app.jobs.viewer.as_ref().is_some_and(|v| {
                let Some((group, i)) = v.gallery.test_opened() else {
                    return false;
                };
                v.gallery.nodes[group][i].still().is_some_and(|s| {
                    s.pixels.resolution() == size
                        && s.pixels.pixels().iter().all(|p| p.to_array()[..3] == rgb)
                })
            })
        })
    }

    #[test]
    #[ignore = "由 scripts/compat/assets_live.py --indexed 启动带资产库的后端"]
    fn indexed_asset_browser() -> Result<()> {
        let base = std::env::var("BETTER_CUI_ASSETS_TEST")?;
        ensure!(base == "http://127.0.0.1:18236");
        let mut a = App::new(json!({"nodes":[], "links":[], "version":0.4}), None, base);
        a.library.profile.id = std::env::var("BETTER_CUI_ASSETS_OWNER")?;
        let ctx = Context::default();
        let doc = a.doc.clone();
        for _ in 0..3 {
            tick(&ctx, &mut a, vec![]);
        }
        keypress(&ctx, &mut a, Key::A);
        wait(&ctx, &mut a, |app| {
            app.assets.as_ref().is_some_and(|s| {
                s.items.len() == 1
                    && s.items[0].count == 2
                    && s.thumbs.texture(&s.items[0].asset.url).is_some()
            })
        })?;
        let click = |a: &mut App, label: &str| {
            let p = text_control(&ctx, a, label, 0.);
            gesture(&ctx, a, p, p);
        };
        let open = |a: &mut App, label: &str| {
            let p = text_control(&ctx, a, label, 0.);
            gesture(&ctx, a, p, p);
            assert!(a.jobs.viewer.is_none());
            gesture(&ctx, a, p, p);
        };
        // 输出节点的执行顺序由服务决定。按服务实际封面检查首项和下一项。
        let output = &a.assets.as_ref().unwrap().items[0];
        ensure!(output.indexed.len() == 2);
        let first = output.asset.name.clone();
        open(&mut a, &first);
        let mut expected = [([128, 80], [32, 192, 128]), ([80, 64], [160, 48, 112])];
        if first == "extra_00001_.png" {
            expected.reverse();
        }
        preview(&ctx, &mut a, expected[0].0, expected[0].1)?;
        keypress(&ctx, &mut a, Key::ArrowRight);
        preview(&ctx, &mut a, expected[1].0, expected[1].1)?;
        keypress(&ctx, &mut a, Key::Escape);
        click(&mut a, "导入");
        wait(&ctx, &mut a, |app| {
            app.assets
                .as_ref()
                .is_some_and(|s| s.inputs && s.items.len() == 100 && s.next.is_some())
        })?;
        // 前 100 条里没有 fixture-000，但名称足够接近的 97 张也会命中。
        let shelf = a.assets.as_mut().unwrap();
        shelf.query = "fixture-000".into();
        shelf.order = Order::Az;
        shelf.filter();
        ensure!(shelf.view.len() == 97);
        click(&mut a, "加载更多");
        wait(&ctx, &mut a, |app| {
            app.assets
                .as_ref()
                .is_some_and(|s| s.items.len() == 102 && s.next.is_none())
        })?;
        let shelf = a.assets.as_mut().unwrap();
        ensure!(
            shelf.view.len() == 99 && shelf.items[shelf.view[0]].asset.name == "fixture-000.png"
        );
        shelf.query = "样片 A".into();
        shelf.filter();
        ensure!(shelf.view.len() == 1);
        open(&mut a, "样片 A.png");
        preview(&ctx, &mut a, [96, 64], [226, 76, 54])?;
        keypress(&ctx, &mut a, Key::Escape);
        let shelf = a.assets.as_mut().unwrap();
        shelf.query = "fixture-000".into();
        shelf.filter();
        ensure!(shelf.view.len() == 99);
        // 搜索框也会绘制查询词。用含扩展名的标签定位卡片，避免点回输入框。
        open(&mut a, "fixture-000.png");
        preview(&ctx, &mut a, [32, 32], [0, 31, 60])?;
        keypress(&ctx, &mut a, Key::Escape);
        // 同名异色文件要由真实指针拖到空图，再经正式导出路径交给后端取像素。
        // 只允许新建测试文件，拒绝覆盖启动脚本之外已经存在的文件。
        let shelf = a.assets.as_mut().unwrap();
        shelf.query = "nested".into();
        shelf.filter();
        ensure!(shelf.view.len() == 1, "没有唯一的子目录文件");
        let start = text_control(&ctx, &mut a, "blue.png", 0.);
        let end = a.canvas.viewport.center();
        gesture(&ctx, &mut a, start, end);
        wait(&ctx, &mut a, |app| {
            app.assets.as_ref().is_some_and(|s| s.placement.is_none())
        })?;
        ensure!(
            a.doc["nodes"][0]["widgets_values"][0] == "nested/blue.png",
            "未放入指定文件 · {}",
            a.status
        );
        // 后端执行和画布预览使用不同路径。两者都必须命中子目录中的棕色图。
        let input = crate::gallery::input_key("nested/blue.png");
        wait(&ctx, &mut a, |app| app.gallery.nodes.contains_key(&input))?;
        let image = a.gallery.nodes[&input][0].preview_pixels();
        ensure!(
            image.resolution() == [96, 64]
                && image
                    .pixels()
                    .iter()
                    .all(|p| p.to_array()[..3] == [176, 128, 32])
        );
        let api = prompt::export_graph(&a.doc, &a.catalog)?;
        let file = std::fs::File::create_new(std::env::var("BETTER_CUI_ASSETS_EXPORT")?)?;
        serde_json::to_writer(file, &api)?;
        a.history(false);
        a.library.profile.id.clear();
        tick(&ctx, &mut a, vec![]);
        ensure!(a.assets.is_none() && a.doc == doc && a.undo.is_empty());
        println!("assets_indexed inputs=102 pages=2 outputs=2 groups=1 pixels=ok owner_reset=ok");
        Ok(())
    }
}
