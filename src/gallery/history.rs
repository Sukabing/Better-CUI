//! 任务结果查看器独立持有图库，不接收当前工作流的运行事件。
//! 先展开任务的输出清单，再按需下载原件。关闭时释放接收端，迟到结果无法进入其他任务。
use super::*;
use crate::graph::{list, text};
use anyhow::Context as _;
use serde_json::Value as V;
use std::sync::mpsc::Receiver;

mod document;
mod draw_check;

#[derive(Clone)]
enum Kind {
    Still,
    Media,
    Document,
    // 内联字符串和列表里的截断摘要没有文件。绝不能用空文件名访问 /view。
    Inline { body: Arc<str>, partial: bool },
}

#[derive(Clone)]
pub(crate) struct Asset {
    pub node: String,
    pub name: String,
    pub url: String,
    // 同一条索引记录的列表、缩略图、原件和文本读取必须保持同一个服务端账号。
    owner: String,
    kind: Kind,
}

impl Asset {
    pub(crate) fn still(&self) -> bool {
        matches!(self.kind, Kind::Still)
    }

    pub(crate) fn textual(&self) -> bool {
        matches!(self.kind, Kind::Inline { .. } | Kind::Document)
    }

    fn inline(node: &str, body: &str, partial: bool) -> Self {
        Self {
            node: node.into(),
            name: if partial {
                "文本摘要"
            } else {
                "文本输出"
            }
            .into(),
            url: String::new(),
            owner: String::new(),
            kind: Kind::Inline {
                body: body.into(),
                partial,
            },
        }
    }

    /// 只允许在当前服务的 /view 查询，忽略返回值中的外部 URL 和绝对路径字段。
    pub fn read(base: &str, node: &str, desc: &V) -> Option<Self> {
        if desc["mediaType"] == "text"
            && let Some(value) = desc["content"].as_str()
        {
            return Some(Self::inline(node, value, desc["truncated"] == true));
        }
        let name = desc.get("filename")?.as_str()?;
        let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
        let kind = match ext.as_str() {
            "png" | "jpg" | "jpeg" | "webp" => Kind::Still,
            "txt" | "md" | "json" | "csv" => Kind::Document,
            _ if crate::media::extension(name).is_some() => Kind::Media,
            _ => return None,
        };
        if !matches!(text(&desc["type"]), "output" | "temp" | "input" | "") {
            return None;
        }
        Some(Self {
            node: node.into(),
            name: name.into(),
            url: backend::image_url(base, desc).ok()?,
            owner: String::new(),
            kind,
        })
    }

    /// 只用结构化 UUID 定位索引中的原件。文件名仅用于展示与选解码器；
    /// 远端返回的 preview_url、thumbnail_url 和磁盘路径都不参与请求。
    pub(crate) fn indexed(
        base: &str,
        owner: &str,
        id: uuid::Uuid,
        node: &str,
        name: &str,
    ) -> Option<Self> {
        let mut asset = Self::read(base, node, &serde_json::json!({"filename":name}))?;
        asset.owner = owner.to_owned();
        asset.url = format!("{base}/api/assets/{id}/content?disposition=inline");
        Some(asset)
    }

    /// JS Object.entries 先按数组下标升序列出整数键，再按插入顺序列出其余键。
    /// "03" 和子图路径 "3:8" 均不能当整数。保留重复文件，确保原版下标一致。
    pub fn outputs(base: &str, outputs: &V) -> Vec<Self> {
        let mut nodes: Vec<_> = outputs.as_object().into_iter().flatten().collect();
        nodes.sort_by_key(|(id, _)| {
            id.parse::<u32>()
                .ok()
                .filter(|i| i.to_string() == **id)
                .unwrap_or(u32::MAX)
        });
        let mut items = Vec::new();
        let mut raw = Vec::new();
        for (id, node) in nodes {
            for (kind, rows) in node.as_object().into_iter().flatten() {
                if kind == "animated" {
                    continue;
                }
                if kind == "text" {
                    // SaveText 同时返回原字符串和写入的文件，JSON 文件甚至可能重新排版。
                    // 文件列表的项目和下标与原版一致。纯文本任务才使用完整内联输出。
                    for v in list(rows) {
                        if let Some(value) = v.as_str().or_else(|| v.get(0)?.as_str()) {
                            raw.push((id, value));
                        }
                    }
                    continue;
                }
                items.extend(
                    list(rows)
                        .iter()
                        .filter_map(|desc| Self::read(base, id, desc)),
                );
            }
        }
        if items.is_empty() {
            items.extend(
                raw.into_iter()
                    .map(|(id, body)| Self::inline(id, body, false)),
            );
        }
        items
    }
}

type Image = (egui::ColorImage, Original);
type Pending<T> = (usize, Receiver<Result<T>>);

struct Slot {
    asset: Asset,
    thumbnail: bool,
    failure: Option<String>,
}

// 对齐 MediaLightbox 的 KeepAlive 上限。当前视频也占一个位置。
const RETAINED_VIDEOS: usize = 3;

pub(super) struct Files {
    slots: Vec<Slot>,
    // 每轮只对滚动区内可见的项目取小图，避免打开长视频任务就下载全部原件。
    visible: Vec<usize>,
    preview: Option<Pending<egui::ColorImage>>,
    full: Option<Pending<Image>>,
    // 最多保留三张静态原件。音视频文件最大 1 GiB，切换时立即从缓存移除。
    recent: std::collections::VecDeque<usize>,
    // 队首是刚离开的结果。仅持有本任务的槽号和可复制的标量参数。
    videos: std::collections::VecDeque<(usize, crate::media::VideoBookmark)>,
    fallback: bool,
    reader: document::Reader,
    pub(super) draw_check: Option<draw_check::Panel>,
}

pub(crate) struct History {
    pub gallery: Gallery,
    id: String,
    initial: Asset,
    base: String,
    manifest: Option<Receiver<Result<Vec<Asset>>>>,
    files: Option<Files>,
}

impl History {
    pub fn request(base: &str, id: &str, initial: Asset, multiple: bool) -> Self {
        // 纯文本不计入 outputs_count，1024 字后的内容只有按任务取详情才能取得。
        let manifest = (multiple || matches!(initial.kind, Kind::Inline { .. })).then(|| {
            let base = base.to_owned();
            let id = id.to_owned();
            worker(move || {
                ensure!(backend::valid_id(&id), "任务编号无效");
                let agent = backend::http();
                let items = match backend::get(&agent, &format!("{base}/api/jobs/{id}")) {
                    Ok(data) => {
                        ensure!(data["id"] == id, "历史任务编号不一致");
                        Asset::outputs(&base, &data["outputs"])
                    }
                    Err(_) => {
                        let history = backend::get(&agent, &format!("{base}/history/{id}"))?;
                        Asset::outputs(&base, &history[&id]["outputs"])
                    }
                };
                ensure!(!items.is_empty(), "任务没有可预览的文件或文本");
                Ok(items)
            })
        });
        Self {
            gallery: Gallery {
                opened: true,
                job_results: true,
                ..Default::default()
            },
            id: id.into(),
            base: base.to_owned(),
            initial,
            manifest,
            files: None,
        }
    }

    /// 独立索引已有同任务的文件清单，且可能包含历史已清空的任务。
    /// 直接创建查看器，避免为每项回查 /jobs 或错误地把任务号当作文件号。
    pub(crate) fn indexed(ctx: &Context, id: &str, initial: Asset, assets: Vec<Asset>) -> Self {
        let mut view = Self::request("", id, initial, false);
        // 素材索引并不经过任务结果弹层；保留这里已有的静音预览策略。
        view.gallery.job_results = false;
        view.setup(ctx, assets, false);
        view
    }

    /// 指定任务的命令行入口。快照没有事件循环，先同步准备代表图和第一屏静态
    /// 缩略图。正常窗口只准备代表图，其余项和面板点击一样按需读取。
    pub(crate) fn from_job(ctx: &Context, base: &str, id: &str, snapshot: bool) -> Result<Self> {
        ensure!(backend::valid_id(id), "任务编号无效");
        let agent = backend::http();
        let data = backend::get(&agent, &format!("{base}/api/jobs/{id}"))?;
        ensure!(
            data["id"] == id && data["status"] == "completed",
            "找不到已完成的任务"
        );
        let items = Asset::outputs(base, &data["outputs"]);
        let default = items.first().context("此任务没有可预览的文件或文本")?;
        let desc = &data["preview_output"];
        let main = Asset::read(base, &crate::graph::key(&desc["nodeId"]), desc)
            .unwrap_or_else(|| default.clone());
        let mut viewer = Self::request(base, id, main, false);
        viewer.setup(ctx, items, false);
        let g = &mut viewer.gallery;
        let files = viewer.files.as_mut().unwrap();
        let frames = g.nodes.get_mut(id).unwrap();
        for (i, slot) in files.slots.iter_mut().enumerate() {
            let asset = &slot.asset;
            if i == g.index && asset.textual() {
                files.reader.load_now(i, asset)?;
            } else if i == g.index {
                let (pixels, source) = backend::load_output(&agent, &asset.url, &asset.name, 160)?;
                replace(ctx, &mut frames[i], pixels, Some(Arc::new(source)));
                slot.thumbnail = true;
                files.recent.push_back(i);
            } else if snapshot
                && i < 16
                && asset.still()
                && let Ok(image) = backend::job_thumbnail(&asset.url)
            {
                replace(ctx, &mut frames[i], image, None);
                slot.thumbnail = true;
            }
        }
        if snapshot
            && frames[g.index]
                .original
                .as_ref()
                .is_some_and(|o| o.media.is_none())
        {
            let source = frames[g.index].original.as_ref().unwrap();
            g.detail = Some(Arc::new(Gallery::decode(source, 4096)?));
        }
        Ok(viewer)
    }

    pub(crate) fn verify(&self) -> Result<()> {
        let files = self.files.as_ref().context("任务清单未返回")?;
        let count = files.slots.len();
        let failed = files.slots.iter().filter(|s| s.failure.is_some()).count();
        let loaded = files.slots.iter().filter(|s| s.thumbnail).count();
        ensure!(
            failed == 0
                && self.gallery.opened
                && (!files.recent.is_empty() || files.reader.drawn > 0),
            "历史输出未显示"
        );
        println!(
            "job_gallery items={count} thumbnails={loaded} cached={} failed={failed} submitted=0",
            files.recent.len()
        );
        if files.slots.iter().any(|s| s.asset.textual()) {
            ensure!(files.reader.drawn > 0, "没有绘制历史文本");
            println!(
                "job_text_pages={} max_scroll={:.0}",
                files.reader.visits.len(),
                files.reader.max_scroll
            );
            println!(
                "job_text drawn={} files={} inline={}",
                files.reader.drawn,
                files
                    .slots
                    .iter()
                    .filter(|s| matches!(s.asset.kind, Kind::Document))
                    .count(),
                files
                    .slots
                    .iter()
                    .filter(|s| matches!(s.asset.kind, Kind::Inline { .. }))
                    .count()
            );
        }
        Ok(())
    }

    /// 元数据请求失败时仍允许查看列表中的代表图，明确标出降级，避免误认为只有一项。
    fn setup(&mut self, ctx: &Context, assets: Vec<Asset>, fallback: bool) {
        let index = assets
            .iter()
            .position(|a| {
                a.url == self.initial.url && (!a.url.is_empty() || a.node == self.initial.node)
            })
            .unwrap_or(0);
        let placeholder = Arc::new(egui::ColorImage::filled([1, 1], C::from_rgb(37, 41, 48)));
        let texture = ctx.load_texture(
            "job-placeholder",
            egui::ImageData::Color(placeholder.clone()),
            egui::TextureOptions::LINEAR,
        );
        let frames = assets
            .iter()
            .map(|_| Frame {
                focused: None,
                received: 0,
                thumb: texture.clone(),
                pixels: placeholder.clone(),
                original: None,
            })
            .collect();
        self.gallery.nodes.insert(self.id.clone(), frames);
        self.gallery.open(&self.id, index);
        self.files = Some(Files {
            slots: assets
                .into_iter()
                .map(|asset| Slot {
                    asset,
                    thumbnail: false,
                    failure: None,
                })
                .collect(),
            visible: vec![],
            preview: None,
            full: None,
            recent: Default::default(),
            videos: Default::default(),
            fallback,
            reader: Default::default(),
            draw_check: draw_check::Panel::new(&self.base, &self.id),
        });
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        server: Option<&str>,
        replace: Option<&str>,
    ) -> Option<ViewerAction> {
        let ctx = ui.ctx().clone();
        if self.files.is_none() {
            match self.manifest.as_ref().map(Receiver::try_recv) {
                Some(Err(mpsc::TryRecvError::Empty)) => {
                    if ui.button("返回任务  Esc").clicked()
                        || ctx.input(|i| i.key_pressed(Key::Escape))
                    {
                        self.gallery.close();
                    }
                    ui.spinner();
                    ui.label("正在读取任务输出…");
                    ctx.request_repaint_after(Duration::from_millis(40));
                    return None;
                }
                Some(Ok(Ok(items))) => self.setup(&ctx, items, false),
                other => self.setup(&ctx, vec![self.initial.clone()], other.is_some()),
            }
            self.manifest = None;
        }
        let files = self.files.as_mut().unwrap();
        files.poll(&ctx, &mut self.gallery);
        files.visible.clear();
        // 同下标的另一个任务有独立的文字选择和滚动状态。
        let action = ui
            .push_id(&self.id, |ui| {
                self.gallery.show_inner(ui, server, replace, Some(files))
            })
            .inner;
        if !self.gallery.opened {
            files.videos.clear();
        }
        action
    }
}

/// 单次请求只持有自身的接收端。关闭、清缓存或切换服务器后，即使旧请求仍在
/// 执行，原件也会随发送失败的消息一起释放，不向工作流公共事件队列写入数据。
fn worker<T: Send + 'static>(
    job: impl FnOnce() -> Result<T> + Send + 'static,
) -> Receiver<Result<T>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(job());
    });
    rx
}

fn receive<T>(pending: &mut Option<Pending<T>>) -> Option<(usize, Result<T>)> {
    let (i, rx) = pending.as_ref()?;
    let result = match rx.try_recv() {
        Ok(value) => value,
        Err(mpsc::TryRecvError::Empty) => return None,
        Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("媒体读取中断")),
    };
    let i = *i;
    *pending = None;
    Some((i, result))
}

impl Files {
    pub(super) fn leave_video(&mut self, index: usize, player: &crate::media::Player) {
        if let Some(mark) = player.video_bookmark() {
            self.videos.push_front((index, mark));
            self.videos.truncate(RETAINED_VIDEOS);
        }
    }

    /// 原版按结果 URL 区分视频。同一任务内重复出现的原件共享位置，不同子目录
    /// 下的同名视频互不影响。进入音频、图片或文本不会挤掉已有视频。
    pub(super) fn enter_video(&mut self, index: usize, player: &mut crate::media::Player) {
        if player.video_bookmark().is_none() {
            return;
        }
        let current = &self.slots[index].asset;
        if let Some(at) = self.videos.iter().position(|&(i, _)| {
            let saved = &self.slots[i].asset;
            i == index
                || (!current.url.is_empty()
                    && current.url == saved.url
                    && current.owner == saved.owner)
        }) && let Some((_, mark)) = self.videos.remove(at)
        {
            player.restore_video(mark);
        }
        self.videos.truncate(RETAINED_VIDEOS - 1);
    }

    pub(super) fn caption(&self, i: usize) -> String {
        let a = &self.slots[i].asset;
        let suffix = if self.fallback {
            " · 仅代表图"
        } else {
            ""
        };
        format!("节点 #{} · {}{suffix}", a.node, a.name)
    }

    pub(super) fn visible(&mut self, i: usize) {
        self.visible.push(i);
    }

    pub(super) fn placeholder(&mut self, ui: &mut Ui, i: usize, area: Rect) {
        let failed = self.slots[i].failure.clone();
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((area.height() * 0.5 - 32.).max(0.));
                if let Some(reason) = failed {
                    ui.label(format!("此项不可用 · {reason}"));
                    if ui.button("重试").clicked() {
                        self.slots[i].failure = None;
                    }
                } else {
                    ui.spinner();
                    ui.label(if self.is_text(i) {
                        "正在读取文本…"
                    } else {
                        "正在读取原件…"
                    });
                }
            });
        });
        ui.ctx().request_repaint_after(Duration::from_millis(40));
    }

    fn poll(&mut self, ctx: &Context, g: &mut Gallery) {
        let current = g.index;
        let frames = g.nodes.get_mut(&g.current).unwrap();
        if let Some((i, result)) = receive(&mut self.preview) {
            self.slots[i].thumbnail = true;
            if frames[i].original.is_none()
                && let Ok(image) = result
            {
                replace(ctx, &mut frames[i], image, None);
            }
        }
        if let Some((i, result)) = receive(&mut self.full) {
            match result {
                Ok((pixels, source)) => {
                    self.slots[i].thumbnail = true;
                    replace(ctx, &mut frames[i], pixels, Some(Arc::new(source)));
                    self.recent.push_back(i);
                }
                Err(e) => self.slots[i].failure = Some(format!("{e:#}")),
            }
        }
        self.recent.retain(|&i| {
            if i != current
                && frames[i]
                    .original
                    .as_ref()
                    .is_some_and(|s| s.media.is_some())
            {
                frames[i].original = None;
                return false;
            }
            true
        });
        if let Some(pos) = self.recent.iter().position(|&i| i == current) {
            self.recent.remove(pos);
            self.recent.push_back(current);
        }
        while self.recent.len() > 3 {
            if let Some(i) = self.recent.pop_front() {
                frames[i].original = None;
            }
        }
        self.reader.poll(ctx, current, &mut self.slots[current]);
        if self.full.is_none()
            && !self.slots[current].asset.textual()
            && frames[current].original.is_none()
            && self.slots[current].failure.is_none()
        {
            let item = self.slots[current].asset.clone();
            self.full = Some((
                current,
                worker(move || {
                    backend::scoped_output(
                        &backend::http(),
                        &item.url,
                        &item.name,
                        160,
                        &item.owner,
                    )
                }),
            ));
        }
        if self.preview.is_none()
            && let Some(&i) = self.visible.iter().find(|&&j| {
                j != current
                    && !self.slots[j].thumbnail
                    && self.slots[j].asset.still()
                    && self.full.as_ref().is_none_or(|(k, _)| *k != j)
            })
        {
            let item = self.slots[i].asset.clone();
            self.preview = Some((
                i,
                worker(move || backend::scoped_thumbnail(&item.url, &item.owner)),
            ));
        }
        if self.full.is_some() || self.preview.is_some() {
            ctx.request_repaint_after(Duration::from_millis(40));
        }
    }
}

fn replace(
    ctx: &Context,
    frame: &mut Frame,
    image: egui::ColorImage,
    source: Option<Arc<Original>>,
) {
    frame.pixels = Arc::new(image);
    // 占位纹理由所有未打开项共用，不能对其原位 set。
    frame.thumb = ctx.load_texture(
        "job-output",
        egui::ImageData::Color(frame.pixels.clone()),
        egui::TextureOptions::LINEAR,
    );
    frame.original = source;
}

#[cfg(test)]
impl History {
    /// 直接注入已解码的合成结果，保留真实任务查看器的来源标记、播放条与输入路径。
    /// 一开始就填好原件和缩略图，避免在离线回归中排队加载网络资源。
    pub(crate) fn test_media(ctx: &Context, pixels: egui::ColorImage, source: Original) -> Self {
        let asset = Asset {
            node: "2".into(),
            name: format!("test.{}", source.extension),
            url: String::new(),
            owner: String::new(),
            kind: Kind::Media,
        };
        let mut viewer = Self::request("", "offline", asset.clone(), false);
        viewer.setup(ctx, vec![asset], false);
        let frame = &mut viewer.gallery.nodes.get_mut("offline").unwrap()[0];
        replace(ctx, frame, pixels, Some(Arc::new(source)));
        viewer.files.as_mut().unwrap().slots[0].thumbnail = true;
        viewer
    }

    /// 将同一段合成片映射为不同 URL，覆盖同内容不同文件和重复地址两种情况。
    pub(crate) fn test_video_pages(ctx: &Context, keys: &[usize]) -> Self {
        let assets = keys
            .iter()
            .map(|key| Asset {
                node: "2".into(),
                name: format!("clip{key}.mp4"),
                url: format!("/view?filename=clip{key}.mp4"),
                owner: String::new(),
                kind: Kind::Media,
            })
            .collect::<Vec<_>>();
        let mut viewer = Self::request("", "offline", assets[0].clone(), false);
        viewer.setup(ctx, assets, false);
        viewer
    }

    /// 只替换网络取回动作，每次都从源文件创建新的临时文件。原件淘汰、
    /// 键盘轮转和查看器关闭仍走 History::show 的正常路径。
    pub(crate) fn test_video_frame(
        &mut self,
        ctx: &Context,
        path: &std::path::Path,
        events: Vec<egui::Event>,
    ) -> Result<(usize, usize)> {
        let i = self.gallery.index;
        let frame = &mut self.gallery.nodes.get_mut("offline").unwrap()[i];
        if frame.original.is_none() {
            let (pixels, source) = crate::media::local(path)?;
            replace(ctx, frame, pixels, Some(Arc::new(source)));
            self.files.as_mut().unwrap().recent.push_back(i);
        }
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            events,
            ..Default::default()
        };
        ctx.run_ui(raw, |ui| {
            assert!(self.show(ui, None, None).is_none());
        })
        .textures_delta
        .clear();
        Ok((
            self.gallery.index,
            self.files.as_ref().unwrap().videos.len(),
        ))
    }

    pub(crate) fn ready(&self, index: usize, reference: &V) -> Result<bool> {
        let Some(files) = &self.files else {
            return Ok(false);
        };
        let names: Vec<_> = files
            .slots
            .iter()
            .map(|s| serde_json::json!([s.asset.node, s.asset.name]))
            .collect();
        ensure!(
            V::Array(names) == reference["assets"]
                && self.gallery.index == index
                && !files.fallback,
            "历史列表或选中项不同，当前 {} 期望 {index}",
            self.gallery.index
        );
        ensure!(
            files.slots[index].failure.is_none(),
            "读取原件失败 {:?}",
            files.slots[index].failure
        );
        Ok(self.gallery.nodes[&self.id][index].original.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 以原版任务弹层的三张合成图为对照，读取实际提交 CPU 合成的矩形。
    /// 直接填好全部任务项，不请求服务；桌面缩放 200% 时仍按逻辑尺寸打开小图。
    #[test]
    fn history_lightbox_intrinsic_size_and_switch() -> Result<()> {
        use egui::{Event, Modifiers, PointerButton, RawInput, ViewportId};
        let assets = ["small.png", "large.png", "portrait.png"].map(|name| Asset {
            node: "7".into(),
            name: name.into(),
            url: name.into(),
            owner: String::new(),
            kind: Kind::Still,
        });
        let ctx = Context::default();
        let mut viewer = History::request("", "offline", assets[0].clone(), false);
        viewer.setup(&ctx, assets.to_vec(), false);
        for (i, (w, h)) in [(128, 64), (2000, 1000), (80, 160)].into_iter().enumerate() {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(w, h, image::Rgba([0, 0, 255, 255]))
                .write_to(&mut out, image::ImageFormat::Png)?;
            let (thumb, size) = backend::decode_scaled(out.get_ref(), 160)?;
            let original = Original::store(out.get_ref(), size)?;
            let frame = &mut viewer.gallery.nodes.get_mut("offline").unwrap()[i];
            replace(&ctx, frame, thumb, Some(Arc::new(original)));
            viewer.files.as_mut().unwrap().slots[i].thumbnail = true;
        }
        let draw = |viewer: &mut History, events| {
            let mut raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 900.))),
                events,
                ..Default::default()
            };
            raw.viewports
                .get_mut(&ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(2.);
            ctx.run_ui(raw, |ui| {
                assert!(viewer.show(ui, None, None).is_none());
            })
        };
        let press = |viewer: &mut History, key| {
            let events = [true, false].map(|pressed| Event::Key {
                key,
                pressed,
                physical_key: None,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
            let _ = draw(viewer, events.into());
        };
        let size = |v: &History| v.gallery.blit.as_ref().unwrap().target.size();
        for _ in 0..3 {
            let _ = draw(&mut viewer, vec![]);
        }
        assert_eq!(ctx.pixels_per_point(), 2.);
        assert_eq!(size(&viewer), vec2(128., 64.));
        for expected in [vec2(1152., 576.), vec2(80., 160.), vec2(128., 64.)] {
            press(&mut viewer, Key::ArrowRight);
            assert!(
                (size(&viewer) - expected).length() < 0.01,
                "{:?}",
                size(&viewer)
            );
        }
        // 「实际像素」按物理像素计算，「适应」仍可显式放大。离开后不能把
        // 两种模式的倍率带进下一张小图。
        press(&mut viewer, Key::Num1);
        assert_eq!(size(&viewer), vec2(64., 32.));
        let at = draw(&mut viewer, vec![])
            .shapes
            .iter()
            .find_map(|s| {
                if let egui::Shape::Text(t) = &s.shape
                    && t.galley.text() == "适应"
                {
                    Some(t.pos + t.galley.size() * 0.5)
                } else {
                    None
                }
            })
            .expect("没有适应按钮");
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let _ = draw(&mut viewer, vec![Event::PointerMoved(at), button(true)]);
        let _ = draw(&mut viewer, vec![button(false)]);
        assert!(size(&viewer).x > 128.);
        press(&mut viewer, Key::ArrowLeft);
        assert_eq!(size(&viewer), vec2(80., 160.));
        press(&mut viewer, Key::Escape);
        assert!(!viewer.gallery.opened && viewer.gallery.blit.is_none());
        Ok(())
    }

    /// 只观察 egui 平台命令，不改测试机的剪贴板。原件和预览都在内存生成，
    /// 两个槽位均已准备好，历史查看器不会请求任何远程资源。
    #[test]
    fn history_image_copy_click_and_switch() -> Result<()> {
        use egui::{
            Event, Key, Modifiers, OutputCommand, PointerButton, Pos2, RawInput, Rect, vec2,
        };
        let ctx = Context::default();
        let assets = ["a.png", "b.png"].map(|name| Asset {
            node: "7".into(),
            name: name.into(),
            url: name.into(),
            owner: String::new(),
            kind: Kind::Still,
        });
        let mut viewer = History::request("", "offline", assets[1].clone(), false);
        viewer.setup(&ctx, assets.to_vec(), false);
        for (i, (width, rgba)) in [(37, [255u8, 0, 0, 255]), (5001, [0u8, 255, 0, 128])]
            .into_iter()
            .enumerate()
        {
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(width, 17, image::Rgba(rgba))
                .write_to(&mut png, image::ImageFormat::Png)?;
            let (pixels, size) = backend::decode_scaled(png.get_ref(), 160)?;
            let original = super::super::Original::store(png.get_ref(), size)?;
            let frame = &mut viewer.gallery.nodes.get_mut("offline").unwrap()[i];
            replace(&ctx, frame, pixels, Some(Arc::new(original)));
            viewer.files.as_mut().unwrap().slots[i].thumbnail = true;
        }
        let draw = |viewer: &mut History, events| {
            ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    assert!(viewer.show(ui, None, None).is_none());
                },
            )
        };
        let copied = |out: egui::FullOutput| {
            out.platform_output.commands.into_iter().find_map(|cmd| {
                if let OutputCommand::CopyImage(img) = cmd {
                    Some(img)
                } else {
                    None
                }
            })
        };
        for _ in 0..4 {
            let _ = draw(&mut viewer, vec![]);
        }
        let pos = draw(&mut viewer, vec![])
            .shapes
            .iter()
            .find_map(|s| {
                if let egui::Shape::Text(t) = &s.shape
                    && t.galley.text() == "复制图片"
                {
                    Some(t.pos + t.galley.size() * 0.5)
                } else {
                    None
                }
            })
            .expect("没有图片复制按钮");
        let press = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        assert!(
            copied(draw(
                &mut viewer,
                vec![Event::PointerMoved(pos), press(true)]
            ))
            .is_none()
        );
        let mut image = copied(draw(&mut viewer, vec![press(false)]));
        for _ in 0..400 {
            if image.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            image = copied(draw(&mut viewer, vec![]));
        }
        let image = image.expect("大图解码后没有发送剪贴板命令");
        assert_eq!(image.resolution(), [5001, 17]);
        assert_eq!(image.pixels()[0], C::from_rgba_unmultiplied(0, 255, 0, 128));
        assert!(!viewer.gallery.actual_size && !viewer.gallery.full_detail);
        assert!(copied(draw(&mut viewer, vec![])).is_none());

        // 切图与复制同时发生时不把晚到的大图写入剪贴板。下一次复制应选新图。
        let left = Event::Key {
            key: Key::ArrowLeft,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert!(copied(draw(&mut viewer, vec![Event::Copy, left])).is_none());
        assert!(viewer.gallery.copy_image.is_none());
        let next = copied(draw(&mut viewer, vec![Event::Copy])).expect("快捷键未复制新图");
        assert_eq!(next.resolution(), [37, 17]);
        assert_eq!(next.pixels()[0], C::RED);
        Ok(())
    }

    #[test]
    fn history_media_items() {
        let a = json!({"filename":"测试+#.png","type":"temp","url":"https://invalid.example/img"});
        let b = json!({"filename":"音频.flac","type":"output"});
        let outputs = json!({"3:8":{"images":[a]},"12":{"images":[a,a]},"04":{"audio":[b]},
            "2":{"animated":[true],"text":["说明"],"gifs":[{"filename":"片段.mp4"}]},
            "5":{"images":[{"filename":"x.png","type":"wrong"},{"filename":"readme.txt"}]}});
        let items = Asset::outputs("http://127.0.0.1:18199", &outputs);
        assert_eq!(
            items.iter().map(|i| i.node.as_str()).collect::<Vec<_>>(),
            ["2", "5", "12", "12", "3:8", "04"]
        );
        assert!(
            items[2].url.starts_with("http://127.0.0.1:18199/view?")
                && items[2].url.contains("%2B%23")
        );
        assert_eq!(items[2].url, items[3].url);
        assert!(!items[0].still() && !items[5].still() && items[1].textual());
    }

    #[test]
    fn history_media_metadata_fallback() {
        let ctx = Context::default();
        let a = Asset {
            node: "7".into(),
            name: "A.png".into(),
            url: "unused".into(),
            owner: String::new(),
            kind: Kind::Still,
        };
        let mut viewer = History::request("", "offline", a.clone(), false);
        viewer.setup(&ctx, vec![a], true);
        assert!(
            viewer
                .files
                .as_ref()
                .unwrap()
                .caption(0)
                .contains("仅代表图")
        );
        assert!(viewer.gallery.opened && viewer.gallery.nodes["offline"][0].original.is_none());
    }
}
