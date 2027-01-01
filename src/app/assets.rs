//! 默认本机前端的素材侧栏。已生成文件来自任务代表输出，导入文件来自 input 根目录。
//! 只读浏览时绝不恢复工作流或提交任务。点击时再由现有 CPU 查看器打开原件。
use super::*;
use crate::gallery::history::{Asset, History};

const PAGE: usize = 200;

struct Item {
    id: String,
    asset: Asset,
    count: u64,
    search: String,
}
impl Item {
    fn new(id: String, asset: Asset, count: u64) -> Self {
        let search = asset.name.to_lowercase();
        Self {
            id,
            asset,
            count,
            search,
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
        Some(Self::new(
            format!("input-{index}"),
            Asset::read(base, "导入", &desc)?,
            1,
        ))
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
        Some(Self::new(
            id.to_owned(),
            Asset::read(base, &key(&desc["nodeId"]), desc)?,
            count,
        ))
    }
}

struct Page {
    items: Vec<Item>,
    next: Option<usize>,
}
fn read(base: &str, owner: &library::Profile, inputs: bool, offset: usize) -> Result<Page> {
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
        next: more.then_some(end),
    })
}

#[derive(Default)]
pub(super) struct Shelf {
    inputs: bool,
    owner: String,
    items: Vec<Item>,
    ids: BTreeSet<String>,
    view: Vec<usize>,
    query: String,
    kind: usize,
    oldest: bool,
    next: Option<usize>,
    pending: Option<Receiver<Result<Page>>>,
    error: String,
    thumbs: jobs::Thumbs,
}

impl Shelf {
    fn request(&mut self, base: &str, profile: &library::Profile, offset: usize) {
        if offset == 0 {
            self.items.clear();
            self.view.clear();
            self.ids.clear();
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
            let _ = tx.send(read(&base, &profile, inputs, offset));
        });
    }

    fn filter(&mut self) {
        let query = self.query.trim().to_lowercase();
        self.view = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| {
                let category = if i.asset.textual() {
                    3
                } else if i.asset.still() {
                    1
                } else {
                    2
                };
                (self.kind == 0 || self.kind == category)
                    && query.split_whitespace().all(|part| i.search.contains(part))
            })
            .map(|(idx, _)| idx)
            .collect();
        if self.oldest {
            self.view.reverse();
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.pending.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(page)) => {
                self.items.extend(
                    page.items
                        .into_iter()
                        .filter(|item| self.ids.insert(item.id.clone())),
                );
                self.next = page.next;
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
                self.request(base, profile, 0);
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
                    self.request(base, profile, 0);
                }
            }
            if ui
                .button(if self.oldest {
                    "最早优先"
                } else {
                    "最新优先"
                })
                .on_hover_text("对已加载的素材排序")
                .clicked()
            {
                self.oldest = !self.oldest;
                self.filter();
            }
        });
        if ui
            .add(egui::TextEdit::singleline(&mut self.query).hint_text("搜索已加载的文件名"))
            .changed()
        {
            self.filter();
        }
        ui.horizontal_wrapped(|ui| {
            for (n, label) in ["全部", "图片", "音视频", "文本"].into_iter().enumerate() {
                if ui.selectable_value(&mut self.kind, n, label).changed() {
                    self.filter();
                }
            }
        });
        if !self.error.is_empty() {
            ui.colored_label(C::LIGHT_RED, &self.error);
        }
        ui.horizontal(|ui| {
            ui.label(format!("{} / {} 项", self.view.len(), self.items.len()));
            if self.pending.is_some() {
                ui.spinner();
            } else if let Some(offset) = self.next
                && ui.button("加载更多").clicked()
            {
                self.request(base, profile, offset);
            }
        });
        ui.separator();
        let columns = ((ui.available_width() / 138.) as usize).clamp(1, 6);
        let width =
            (ui.available_width() - ui.spacing().item_spacing.x * (columns - 1) as f32 - 10.)
                / columns as f32;
        egui::ScrollArea::vertical()
            .id_salt(("asset-list", self.inputs, self.kind, self.oldest))
            .show_rows(ui, 116., self.view.len().div_ceil(columns), |ui, rows| {
                let visible = &self.view[(rows.start * columns).min(self.view.len())
                    ..(rows.end * columns).min(self.view.len())];
                self.thumbs.poll_visible(
                    ui.ctx(),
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
                            let (rect, response) =
                                ui.allocate_exact_size(vec2(width, 116.), egui::Sense::click());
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
                            let name: String = asset.name.chars().take(50).collect();
                            painter.with_clip_rect(rect.shrink(3.)).text(
                                rect.left_bottom() + vec2(5., -12.),
                                egui::Align2::LEFT_CENTER,
                                name,
                                egui::FontId::proportional(12.),
                                C::WHITE,
                            );
                            if response.on_hover_text(&asset.name).clicked() {
                                *viewer = Some(Box::new(History::request(
                                    base,
                                    &item.id,
                                    asset.clone(),
                                    item.count > 1,
                                )));
                            }
                        }
                    });
                }
            });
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
        shelf.request(&self.base, &self.library.profile, 0);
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
        let mut job = json!({"id":"job1","preview_output":{"filename":"last.png","type":"temp",
            "nodeId":"9","url":"https://invalid.example"},"status":"failed","outputs_count":4});
        assert!(Item::output(base, &job).is_none());
        job["status"] = json!("completed");
        let output = Item::output(base, &job).unwrap();
        assert!(output.asset.url.starts_with("http://localhost:8188/view?") && output.count == 4);
        let mut shelf = Shelf {
            items: vec![input, output],
            oldest: true,
            ..Default::default()
        };
        shelf.filter();
        assert_eq!(shelf.view, [1, 0]);
        shelf.query = "猫 PNG".to_owned();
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

    fn wait(ctx: &Context, a: &mut App, ready: impl Fn(&App) -> bool) -> Result<()> {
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
                "等待素材视图超时"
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
        keypress(&ctx, &mut a, Key::A);
        ensure!(a.assets.is_none() && a.doc == doc && a.undo.is_empty());
        println!("assets_live inputs=2 outputs=1 preview=ok");
        Ok(())
    }
}
