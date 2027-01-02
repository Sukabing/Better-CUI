//! 批量输出、采样进度和本地预览共享 CPU 图片查看器。
//! 保留原始字节以便无损导出带工作流的 PNG；画布只常驻缩略图，选中后
//! 才在后台读取大图。临时文件随批次被替换、文档关闭或进程正常退出释放。
use crate::{backend, canvas::BLUE};
use anyhow::{Result, ensure};
use egui::{
    Color32 as C, Context, Key, Painter, Pos2, Rect, Sense, TextureHandle, Ui, Vec2, pos2, vec2,
};
use std::{
    collections::BTreeMap,
    io::Write,
    path::Path,
    sync::{Arc, mpsc},
    time::Duration,
};
use tempfile::{NamedTempFile, TempPath};

/// 保留点击那一帧的原件，即使同帧切图，操作也不会落在另一张图片上。
pub(crate) enum ViewerAction {
    Workflow(Arc<Original>),
    Execution(Arc<Original>),
    Upload(Still, Destination),
}

/// 在用户点击时固定原件和缩略图。批次切换、清缓存或迟到的输出都不能换掉上传内容。
/// 两个 Arc 共享已有缓存，原图在最后一个引用消失时由 TempPath 回收。
pub(crate) struct Still {
    pub source: Arc<Original>,
    pub(crate) pixels: Arc<egui::ColorImage>,
}

#[derive(Clone, Copy)]
pub(crate) enum Destination {
    New,
    Selected,
}

pub struct Original {
    /// 只对后端返回的单段视频记录来源。上传素材、静态图和多段批次均无此标记。
    pub(crate) video_tag: Option<crate::video_edit::reference::Tag>,
    pub(crate) path: TempPath,
    pub media: Option<crate::media::Info>,
    /// 原生视频和动图的逐帧显示起点。悬停和查看器通过原文件的 Arc 共用。
    pub(crate) frame_starts: Vec<f64>,
    pub size: [usize; 2],
    pub(crate) extension: &'static str,
}
impl Original {
    pub fn store(bytes: &[u8], size: [usize; 2]) -> Result<Self> {
        let format = image::guess_format(bytes)?;
        let extension = match format {
            image::ImageFormat::Png => "png",
            image::ImageFormat::Jpeg => "jpg",
            image::ImageFormat::WebP => "webp",
            _ => anyhow::bail!("暂不支持这种原图格式"),
        };
        let mut file = NamedTempFile::new()?;
        file.write_all(bytes)?;
        Ok(Self {
            video_tag: None,
            path: file.into_temp_path(),
            media: None,
            frame_starts: vec![],
            size,
            extension,
        })
    }
    /// 不重新编码，透明度、色彩配置和 ComfyUI 的 workflow / prompt 块都原样保留。
    pub fn save(&self, dest: &Path) -> Result<()> {
        ensure!(
            dest.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(self.extension)
                    || self.extension == "jpg" && ext.eq_ignore_ascii_case("jpeg")),
            "请使用 .{} 扩展名",
            self.extension
        );
        let mut out = NamedTempFile::new_in(dest.parent().unwrap_or(Path::new(".")))?;
        let mut source = std::fs::File::open(&self.path)?;
        std::io::copy(&mut source, &mut out)?;
        out.as_file().sync_all()?;
        out.persist(dest)?;
        Ok(())
    }
}
mod batch_grid;
pub(crate) mod history;
mod image_copy;
mod lightbox;
mod zoom_pane;
pub use batch_grid::GridHit;

pub struct Frame {
    // 只用每个批次首帧的下标。批次被替换或清缓存时与原图一同释放。
    focused: Option<usize>,
    // 节点 ID 的字典序与执行顺序无关，尤其是子图。只在当前批次被移除时比较。
    received: u64,
    pub thumb: TextureHandle,
    pixels: Arc<egui::ColorImage>,
    pub original: Option<Arc<Original>>,
}
impl Frame {
    /// 导入预览只缓存缩略像素。测试不能要求它持有供另存或回传使用的原件。
    #[cfg(test)]
    pub(crate) fn preview_pixels(&self) -> &egui::ColorImage {
        &self.pixels
    }

    /// 回传时保留原件及缩略图的共享引用，不能从显示纹理重编码。
    pub(crate) fn still(&self) -> Option<Still> {
        let source = self.original.as_ref()?;
        (source.media.is_none() && matches!(source.extension, "png" | "webp" | "jpg")).then(|| {
            Still {
                source: source.clone(),
                pixels: self.pixels.clone(),
            }
        })
    }

    fn size(&self) -> [usize; 2] {
        self.original
            .as_ref()
            .map_or_else(|| self.thumb.resolution(), |o| o.size)
    }
}

/// 一个解码任务最多同时持有一张大图。快速切图时先让旧任务结束；
/// 通过 Arc 身份检查丢弃过时结果，不能用容易重用的节点 ID 匹配。
struct Pending {
    edge: u32,
    source: Arc<Original>,
    rx: mpsc::Receiver<Result<egui::ColorImage>>,
}

pub fn input_key(name: &str) -> String {
    format!("输入 · {name}")
}

#[derive(Default)]
pub struct Gallery {
    // 每个标签只保留最近一次显式请求的原片，复用原文件和句柄。清理媒体时一起释放。
    pub(crate) video_reference: Option<(
        crate::video_edit::reference::Need,
        Arc<Original>,
        TextureHandle,
    )>,
    pub(crate) video_request: Option<crate::video_edit::reference::Request>,
    pub(crate) box_sources: crate::boxes::sources::Cache,
    // 每个图库独立排序，既不依赖系统时间，也不在已移除的分支上保留引用。
    sequence: u64,
    input_keys: std::collections::VecDeque<String>,
    // 各标签独立保留。换批、撤销和清理媒体后仍可取回上次真正入队的种子。
    pub seeds: crate::rgseed::History,
    pub nodes: BTreeMap<String, Vec<Frame>>,
    pub comparisons: BTreeMap<String, Comparison>,
    pub text: BTreeMap<String, String>,
    pub text_open: Option<String>,
    current: String,
    index: usize,
    pub opened: bool,
    zoom: f32,
    // 1:1 随显示器 DPI 重算。滚轮离开等倍后仍保留原图，避免继续放大却退回缩略图。
    actual_size: bool,
    // 原版任务弹层初次打开按图片固有逻辑尺寸显示，只有明确点「适应」才放大小图。
    // 与实际像素模式分开，避免高 DPI 下把 CSS 尺寸误作物理像素。
    history_fit: bool,
    // 任务、独立素材索引和普通画布共用查看器。只有真正的任务输出采用原版
    // ResultVideo/ResultAudio 的按需播放策略，不能把换项时会重置的适应状态当作来源。
    job_results: bool,
    full_detail: bool,
    pan: Vec2,
    pending: Option<Pending>,
    // 只记录发起复制时的静态原件。切图、关闭或替换批次时撤销尚未完成的写入。
    copy_image: Option<Arc<Original>>,
    // 遮罩与图片共享拖拽区域，记住按下点以免从图内拖至背景时误关。
    mask_pressed: bool,
    image_pointer: zoom_pane::ImagePointer,
    detail: Option<Arc<egui::ColorImage>>,
    pub blit: Option<crate::blit::Blit>,
    pub(crate) notice: String,
    pub player: Option<crate::media::Player>,
    popup_video: Option<PopupVideo>,
    hover: Option<Hover>,
    pub hover_frames: usize,
}
/// 画布至多持有一个静音预览。静态首帧保留不变，移开指针立即恢复。
struct Hover {
    player: crate::media::Player,
    texture: Option<TextureHandle>,
}

/// 普通帧由 Blit 在 UI 之后合成，菜单打开时改由 egui 的 CPU 光栅器按图层绘制。
/// 此纹理独立于批次封面，只在弹窗期间存在。弱引用避免暂停帧重复上传，
/// 也防止上一帧的分配地址被复用时误认为画面没有变化。
struct PopupVideo {
    frame: std::sync::Weak<egui::ColorImage>,
    texture: TextureHandle,
}

impl PopupVideo {
    fn paint(cache: &mut Option<Self>, p: &Painter, frame: &Arc<egui::ColorImage>, target: Rect) {
        let pixels = || egui::ImageData::Color(frame.clone());
        let options = egui::TextureOptions::LINEAR;
        let video = cache.get_or_insert_with(|| Self {
            frame: Arc::downgrade(frame),
            texture: p.ctx().load_texture("popup-video", pixels(), options),
        });
        if video.frame.as_ptr() != Arc::as_ptr(frame) {
            video.texture.set(pixels(), options);
            video.frame = Arc::downgrade(frame);
        }
        paint(p, &video.texture, target);
    }
}

/// 对齐 Blit 中播放线的物理像素起点和宽度。先按完整波形定位，再按可见区裁切。
fn paint_playhead(p: &Painter, target: Rect, fraction: f32) {
    let dpi = p.pixels_per_point();
    let x = ((target.left() + target.width() * fraction) * dpi).floor() / dpi;
    let width = (1.5 * dpi).ceil() / dpi;
    let line = Rect::from_min_size(pos2(x, target.top()), vec2(width, target.height()));
    p.with_clip_rect(target)
        .rect_filled(line, 0., C::from_rgb(255, 192, 94));
}

fn fit(area: Rect, size: Vec2) -> Rect {
    let scale = (area.width() / size.x).min(area.height() / size.y);
    Rect::from_center_size(area.center(), size * scale)
}
fn paint(p: &Painter, t: &TextureHandle, r: Rect) {
    p.image(
        t.id(),
        r,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        C::WHITE,
    );
}
impl Gallery {
    /// 释放所有预览持有者，包括播放线程和大图解码接收端。文本结果可能
    /// 是用户唯一的可复制输出，不能随媒体一起丢弃。最后一个 Arc 释放
    /// 时 TempPath 才会删除临时副本，正在退出的解码线程可能短暂持有它。
    pub fn clear_media(&mut self) {
        *self = Self {
            seeds: std::mem::take(&mut self.seeds),
            text: std::mem::take(&mut self.text),
            text_open: self.text_open.take(),
            ..Default::default()
        };
    }

    /// 限制上传记录的预览常驻量。切换运行只移除旧输出，输入可继续复用。
    pub fn input(&mut self, ctx: &Context, name: &str, pixels: egui::ColorImage) {
        self.input_file(ctx, name, pixels, None);
    }
    pub fn input_file(
        &mut self,
        ctx: &Context,
        name: &str,
        pixels: egui::ColorImage,
        source: Option<Original>,
    ) {
        self.cache_input(ctx, name, Arc::new(pixels), source.map(Arc::new));
    }

    /// 只有成功回填到画布的图片才加入输入缓存。若等待时已翻页，保留正在看的另一张。
    pub(crate) fn reuse_input(&mut self, ctx: &Context, name: &str, still: Still) {
        if self.opened
            && self
                .nodes
                .get(&self.current)
                .and_then(|v| v.get(self.index))
                .and_then(|f| f.original.as_ref())
                .is_some_and(|o| Arc::ptr_eq(o, &still.source))
        {
            self.close();
        }
        self.cache_input(ctx, name, still.pixels, Some(still.source));
    }

    fn cache_input(
        &mut self,
        ctx: &Context,
        name: &str,
        pixels: Arc<egui::ColorImage>,
        source: Option<Arc<Original>>,
    ) {
        // 上传同名文件可能替换字节内容，参数摘要不能区分新旧素材。
        if self
            .video_reference
            .as_ref()
            .is_some_and(|(n, _, _)| n.filename.as_deref() == Some(name))
        {
            self.video_reference = None;
        }
        let id = input_key(name);
        self.input_keys.retain(|k| k != &id);
        self.input_keys.push_back(id.clone());
        if self.input_keys.len() > 8
            && let Some(old) = self.input_keys.pop_front()
        {
            if self.current == old {
                self.close();
            }
            self.nodes.remove(&old);
        }
        // 后台输入图可能晚于最终输出返回，不应夺走查看器里选中的输出。
        let selected = (!self.opened
            && self.nodes.contains_key(&self.current)
            && !self.input_keys.contains(&self.current))
        .then(|| (self.current.clone(), self.index));
        self.insert_shared(ctx, id, pixels, source, false);
        if let Some((k, i)) = selected {
            self.select(k, i);
        }
    }
    /// 先用有明确对应关系的上游原件，再查找同一视频端口的最近直通预览。
    /// 同名文件的上传预览由 input_key 绑定，普通结果不能只按节点号猜测。
    pub(crate) fn editor_source(
        &self,
        need: &crate::video_edit::reference::Need,
    ) -> Option<(Arc<Original>, TextureHandle, String)> {
        let valid = |f: &&Frame| {
            f.original.as_ref().and_then(|o| o.media).is_some_and(|m| {
                m.video
                    && m.seconds > 0.
                    && m.seconds.is_finite()
                    && m.fps > 0.
                    && m.fps.is_finite()
            })
        };
        let get = |id: &str| {
            self.nodes
                .get(id)
                .and_then(|batch| match batch.as_slice() {
                    [f] => Some(f),
                    _ => None,
                })
                .filter(valid)
        };
        let take = |f: &Frame, label: String| {
            (f.original.as_ref().unwrap().clone(), f.thumb.clone(), label)
        };
        if let Some((saved, source, tex)) = &self.video_reference
            && saved.key == need.key
        {
            return Some((source.clone(), tex.clone(), "临时原片预览".into()));
        }
        if let Some(f) = get(&need.id)
            && f.original
                .as_ref()?
                .video_tag
                .is_some_and(|tag| need.direct(tag))
        {
            return Some(take(f, format!("上游视频  #{}", need.id)));
        }
        if let Some(file) = &need.filename
            && let Some(f) = get(&input_key(file))
        {
            return Some(take(f, "已载入的输入视频".into()));
        }
        let (id, f) = self
            .nodes
            .keys()
            .filter_map(|id| Some((id, get(id)?)))
            .filter(|(_, f)| {
                f.original
                    .as_ref()
                    .and_then(|o| o.video_tag)
                    .is_some_and(|tag| need.full(tag))
            })
            .max_by_key(|(_, f)| f.received)?;
        Some(take(f, format!("完整预览  #{id}")))
    }

    /// 仅更新选中分支，避免新的文本输出抹掉另一路对照图或正在阅读的结果。
    pub fn begin_branch(&mut self, ids: &std::collections::BTreeSet<String>) {
        if ids.contains(&self.current) {
            self.close();
        }
        if self.text_open.as_ref().is_some_and(|id| ids.contains(id)) {
            self.text_open = None;
        }
        // 新一轮可能从动态提示词、目录或上游随机节点取得不同的原片。
        // 只清理包含来源的分支，独立的文字或图片任务不影响视频预览。
        if self
            .video_reference
            .as_ref()
            .is_some_and(|(n, _, _)| ids.contains(&n.id))
        {
            self.video_reference = None;
        }
        self.box_sources.forget(ids);
        self.nodes.retain(|id, _| !ids.contains(id));
        self.text.retain(|id, _| !ids.contains(id));
        self.comparisons.retain(|id, _| !ids.contains(id));
        // 本次分支可能只返回文字。清掉无效下标，仍在查看的其他分支不动。
        self.ensure_selection();
    }

    pub fn begin_run(&mut self) {
        self.video_reference = None;
        self.box_sources = Default::default();
        self.comparisons.clear();
        self.close();
        self.nodes.retain(|k, _| self.input_keys.contains(k));
        self.text.clear();
        self.text_open = None;
        self.current.clear();
        self.ensure_selection();
    }

    /// 文本预览保持只读。可选择部分内容或显式复制整段。
    pub fn text_window(&mut self, ctx: &Context) {
        let Some(mut id) = self.text_open.take() else {
            return;
        };
        let mut open = true;
        egui::Window::new("文本输出")
            .open(&mut open)
            .default_size(vec2(580., 360.))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("text_node")
                        .selected_text(format!("节点 #{id}"))
                        .show_ui(ui, |ui| {
                            for node in self.text.keys() {
                                ui.selectable_value(&mut id, node.clone(), format!("#{node}"));
                            }
                        });
                    if ui.button("复制全文").clicked() {
                        ctx.copy_text(self.text[&id].clone());
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(self.text[&id].as_str())
                                .wrap()
                                .selectable(true),
                        );
                    });
            });
        if open {
            self.text_open = Some(id);
        }
    }
    /// 采样帧只替换本节点的像素。复用缩略纹理，不能在查看器逐帧重置缩放、
    /// 平移或当前选择。只有第一帧和尺寸变化需要重新计算画布预览空间。
    pub fn live(
        &mut self,
        ctx: &Context,
        id: String,
        pixels: impl Into<Arc<egui::ColorImage>>,
    ) -> bool {
        let pixels = pixels.into();
        if let Some(batch) = self.nodes.get_mut(&id)
            && let [frame] = batch.as_mut_slice()
            && frame.original.is_none()
        {
            self.sequence += 1;
            frame.received = self.sequence;
            let resized = frame.thumb.resolution() != pixels.resolution();
            frame.pixels = pixels;
            frame.thumb.set(
                egui::ImageData::Color(frame.pixels.clone()),
                egui::TextureOptions::LINEAR,
            );
            return resized;
        }
        self.insert(ctx, id, pixels, None, false);
        true
    }
    pub fn insert(
        &mut self,
        ctx: &Context,
        id: String,
        pixels: impl Into<Arc<egui::ColorImage>>,
        original: Option<Original>,
        append: bool,
    ) {
        self.insert_shared(ctx, id, pixels.into(), original.map(Arc::new), append);
    }

    fn insert_shared(
        &mut self,
        ctx: &Context,
        id: String,
        pixels: Arc<egui::ColorImage>,
        original: Option<Arc<Original>>,
        append: bool,
    ) {
        if !append {
            self.comparisons.remove(&id);
        }
        let batch = self.nodes.entry(id.clone()).or_default();
        if !append {
            batch.clear();
        }
        self.sequence += 1;
        batch.push(Frame {
            focused: None,
            received: self.sequence,
            pixels: pixels.clone(),
            thumb: ctx.load_texture(
                "thumbnail",
                egui::ImageData::Color(pixels),
                egui::TextureOptions::LINEAR,
            ),
            original,
        });
        if !self.opened || self.current == id && !append {
            self.select(id, 0);
        }
    }
    /// 回到适应视口时不再持有超出普通查看器预算的大图。
    fn reset_view(&mut self) {
        self.zoom = 1.;
        self.pan = Vec2::ZERO;
        self.actual_size = false;
        if self.full_detail {
            self.full_detail = false;
            self.detail = None;
        }
    }
    fn select(&mut self, id: String, index: usize) {
        self.history_fit = false;
        self.image_pointer = Default::default();
        self.mask_pressed = false;
        self.copy_image = None;
        self.popup_video = None;
        self.player = None;
        self.current = id;
        self.index = index;
        self.reset_view();
        self.detail = None;
        self.notice.clear();
    }
    /// 标题栏、方向键、侧边箭头和底部缩略图都必须在 select 释放播放器前保存。
    fn turn_page(&mut self, id: String, index: usize, files: Option<&mut history::Files>) {
        if self.job_results
            && let (Some(files), Some(player)) = (files, &self.player)
        {
            files.leave_video(self.index, player);
        }
        self.select(id, index);
    }

    pub fn open(&mut self, id: &str, index: usize) {
        if self.nodes.get(id).is_some_and(|v| index < v.len()) {
            self.select(id.into(), index);
            self.opened = true;
        }
    }
    /// 查看器、动画和导出共用同一个有效下标。若当前选项仍在，不重置平移、
    /// 缩放或播放器。失效时优先最近收到的输出批次，后台返回的输入图次之。
    fn ensure_selection(&mut self) -> bool {
        if self
            .nodes
            .get(&self.current)
            .is_some_and(|batch| self.index < batch.len())
        {
            return true;
        }
        self.close();
        let fallback = self
            .nodes
            .iter()
            .filter_map(|(id, batch)| {
                let frame = batch.last()?;
                Some((!self.input_keys.contains(id), frame.received, id))
            })
            .max();
        if let Some((_, _, id)) = fallback {
            self.select(id.clone(), 0);
            true
        } else {
            self.current.clear();
            self.index = 0;
            false
        }
    }

    pub fn latest(&mut self) {
        if self.ensure_selection() {
            self.opened = true;
            self.reset_view();
        }
    }
    /// --probe 遍历所有帧，同时覆盖放大后被视口裁剪的绘制路径。
    pub fn animate(&mut self, s: f32) {
        let index = s as usize % self.nodes[&self.current].len();
        if self.index != index {
            self.select(self.current.clone(), index);
        }
        if !self.actual_size {
            self.zoom = 1. + 0.7 * (1. - (3. * s).cos());
        }
        self.pan = vec2(90. * s.sin(), 50. * (s * 2.).sin());
    }
    /// 只播放已缓存的 AVC 和动图。鼠标扫过节点不会发起下载、启动外部程序或打开声卡。
    pub fn hover_video(&mut self, ctx: &Context, key: Option<(String, usize)>) {
        let source = key
            .and_then(|(id, i)| self.nodes.get(&id)?.get(i)?.original.as_ref())
            .filter(|o| {
                o.media.is_some_and(|info| {
                    matches!(
                        info.codec,
                        crate::media::Codec::OpenH264 | crate::media::Codec::Animation
                    )
                })
            });
        let Some(source) = source else {
            if self.hover.take().is_some() {
                ctx.request_repaint();
            }
            return;
        };
        if !self
            .hover
            .as_ref()
            .is_some_and(|h| h.player.matches(source))
        {
            self.hover = Some(Hover {
                player: crate::media::Player::new(source.clone(), 480),
                texture: None,
            });
        }
        let hover = self.hover.as_mut().unwrap();
        let previous = hover.player.frame.clone();
        hover.player.update(ctx);
        if let Some(frame) = &hover.player.frame
            && previous.as_ref().is_none_or(|old| !Arc::ptr_eq(old, frame))
        {
            let data = egui::ImageData::Color(frame.clone());
            if let Some(t) = &mut hover.texture {
                t.set(data, egui::TextureOptions::LINEAR);
            } else {
                hover.texture =
                    Some(ctx.load_texture("hover-video", data, egui::TextureOptions::LINEAR));
            }
            self.hover_frames += 1;
            ctx.request_repaint();
        }
    }
    pub fn close(&mut self) {
        self.image_pointer = Default::default();
        self.mask_pressed = false;
        self.copy_image = None;
        self.blit = None;
        self.popup_video = None;
        self.hover = None;
        self.player = None;
        self.opened = false;
        self.reset_view();
        self.detail = None;
        self.pending = None;
    }
    /// 限制单张展开后的 RGBA 缓冲，不让灰度或索引图绕过解码器的输入分配限制。
    fn within_budget([w, h]: [usize; 2]) -> bool {
        w.saturating_mul(h) <= 64 * 1024 * 1024
    }
    fn actual_size(&mut self) -> Result<()> {
        let frame = &self.nodes[&self.current][self.index];
        ensure!(
            frame.original.as_ref().is_none_or(|o| o.media.is_none()),
            "仅静态图片支持实际像素"
        );
        let size = frame.size();
        ensure!(
            Self::within_budget(size),
            "原图展开后超过 256 MiB，保留适应模式"
        );
        if self.detail.as_ref().is_some_and(|d| d.resolution() != size) {
            self.detail = None;
        }
        self.full_detail = size[0].max(size[1]) > 4096;
        self.actual_size = true;
        self.pan = Vec2::ZERO;
        self.notice.clear();
        Ok(())
    }

    /// 仅用于命令行指定的初始图片。离屏渲染没有后续事件循环可等待解码完成。
    pub fn prepare_pixels(&mut self) -> Result<()> {
        self.actual_size()?;
        let frame = &self.nodes[&self.current][self.index];
        if let Some(source) = &frame.original
            && frame.pixels.resolution() != source.size
        {
            self.detail = Some(Arc::new(Self::decode(source, self.edge())?));
        }
        Ok(())
    }

    fn edge(&self) -> u32 {
        if self.full_detail
            || self
                .copy_image
                .as_ref()
                .is_some_and(|source| source.size[0].max(source.size[1]) > 4096)
        {
            16384
        } else {
            4096
        }
    }
    fn decode(source: &Original, edge: u32) -> Result<egui::ColorImage> {
        let (pixels, size) = backend::decode_scaled(&std::fs::read(&source.path)?, edge)?;
        ensure!(size == source.size, "预览文件尺寸已改变");
        Ok(pixels)
    }
    fn detail(&mut self, ctx: &Context, files: Option<&mut history::Files>) {
        let edge = self.edge();
        let frame = &self.nodes[&self.current][self.index];
        // 切到小图、采样帧或视频后也要接收并释放上一张大图的结果。若提前返回，
        // 通道可一直占用大图和旧临时文件。切换分辨率时也要丢弃上一档的结果。
        if let Some(task) = &self.pending {
            match task.rx.try_recv() {
                Ok(result)
                    if task.edge == edge
                        && frame
                            .original
                            .as_ref()
                            .is_some_and(|source| Arc::ptr_eq(source, &task.source)) =>
                {
                    match result {
                        Ok(pixels) => {
                            // 仅为复制解码的大图直接交给平台，不改变原来的适应、缩放和预览预算。
                            if self.copy_image.is_some() && edge > 4096 && !self.full_detail {
                                self.send_pixels(ctx, pixels);
                                // 复制可能抢在普通预览之前完成，空闲时仍需补齐 4096 档。
                                if self.detail.is_none() {
                                    ctx.request_repaint();
                                }
                            } else {
                                self.detail = Some(Arc::new(pixels));
                            }
                        }
                        Err(e) => {
                            self.copy_image = None;
                            let fallback = frame.pixels.clone();
                            self.reset_view();
                            self.notice = e.to_string();
                            self.detail = Some(fallback);
                        }
                    }
                    self.pending = None;
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(20));
                }
                _ => self.pending = None,
            }
        }
        let Some(source) = &frame.original else {
            return;
        };
        if source.media.is_some() {
            if !self.player.as_ref().is_some_and(|p| p.matches(source)) {
                self.player = Some(if self.job_results {
                    let mut player = crate::media::Player::job_result(source.clone(), 1920);
                    if let Some(files) = files {
                        files.enter_video(self.index, &mut player);
                    }
                    player
                } else {
                    crate::media::Player::new(source.clone(), 1920)
                });
            }
            let player = self.player.as_mut().unwrap();
            player.update(ctx);
            self.detail = player.frame.clone();
            return;
        }
        if source.size == frame.thumb.resolution()
            || (self.detail.is_some() && self.copy_image.is_none())
            || self.pending.is_some()
        {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let copy = source.clone();
        std::thread::spawn(move || {
            let result = Self::decode(&copy, edge);
            let _ = tx.send(result);
        });
        self.pending = Some(Pending {
            edge,
            source: source.clone(),
            rx,
        });
        ctx.request_repaint_after(Duration::from_millis(20));
    }
    fn export(&mut self) {
        if let Some(source) = &self.nodes[&self.current][self.index].original {
            let name = format!("ComfyUI_{:05}.{}", self.index + 1, source.extension);
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("原始文件", &[source.extension])
                .set_file_name(name)
                .save_file()
            {
                self.notice = match source.save(&path) {
                    Ok(()) => "原文件已保存".into(),
                    Err(e) => e.to_string(),
                };
            }
        }
    }
    /// 图片、音视频与任务输出共用批次索引。按事件顺序处理连续按键，
    /// 只选中最终一项，避免同一帧内为中途经过的文件启动解码。
    fn navigation(&self, ctx: &Context, length: usize) -> Option<usize> {
        if length < 2 || egui::Popup::is_any_open(ctx) {
            return None;
        }
        ctx.input(|i| {
            let mut target = None;
            for event in &i.events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                    && modifiers.is_none()
                {
                    let at = target.unwrap_or(self.index);
                    target = Some(match key {
                        Key::Home => 0,
                        Key::End => length - 1,
                        Key::ArrowLeft => (at + length - 1) % length,
                        Key::ArrowRight => (at + 1) % length,
                        _ => continue,
                    });
                }
            }
            target
        })
    }

    /// 独占中央区域，查看图片时禁止画布快捷键与指针事件穿透。
    pub fn show(
        &mut self,
        ui: &mut Ui,
        upload_server: Option<&str>,
        replace_id: Option<&str>,
    ) -> Option<ViewerAction> {
        self.show_inner(ui, upload_server, replace_id, None)
    }
    /// 历史查看器复用实际像素、平移、播放与原件导出。节点菜单换成当前文件名，
    /// 占位图只参与缩略图导航，在原件到达前不能保存、上传或打开工作流。
    fn show_inner(
        &mut self,
        ui: &mut Ui,
        upload_server: Option<&str>,
        replace_id: Option<&str>,
        mut files: Option<&mut history::Files>,
    ) -> Option<ViewerAction> {
        let mut open = None;
        let ctx = ui.ctx().clone();
        let key = |k| ctx.input(|i| i.key_pressed(k));
        if key(Key::Escape) {
            self.close();
            ctx.request_repaint();
            return None;
        }
        let mut node = self.current.clone();
        let length = self.nodes[&self.current].len();
        let mut target_index = self.navigation(&ctx, length);
        let mut exit = false;
        let mut reset = false;
        let mut pixels = false;
        let mut copy = false;
        let mut save = ctx.input(|i| i.modifiers.command && i.key_pressed(Key::S));
        let frame = &self.nodes[&self.current][self.index];
        let [width, height] = frame.size();
        let media = frame.original.as_ref().and_then(|o| o.media);
        ui.horizontal_wrapped(|ui| {
            exit = ui
                .button(if files.is_some() {
                    "返回任务  Esc"
                } else {
                    "返回画布  Esc"
                })
                .clicked();
            if let Some(files) = &files {
                let caption = files.caption(self.index);
                ui.add_sized([208., 22.], egui::Label::new(&caption).truncate())
                    .on_hover_text(&caption);
            } else {
                // 本地原图属于输入预览，没有节点号。限制长文件名宽度，
                // 使适应与原图导出按钮不会被挤出工具栏。
                let caption = if self.input_keys.contains(&node) {
                    node.clone()
                } else {
                    format!("节点 #{node}")
                };
                egui::ComboBox::from_id_salt("outputs")
                    .width(208.)
                    .truncate()
                    .selected_text(&caption)
                    .show_ui(ui, |ui| {
                        for (id, batch) in &self.nodes {
                            ui.selectable_value(
                                &mut node,
                                id.clone(),
                                format!("#{id}    {} 项", batch.len()),
                            );
                        }
                    })
                    .response
                    .on_hover_text(caption);
            }
            if ui
                .add_enabled(length > 1, egui::Button::new("上一项"))
                .on_hover_text("← 上一项    Home 第一项")
                .clicked()
            {
                target_index = Some((self.index + length - 1) % length);
            }
            ui.label(format!("{} / {}", self.index + 1, length));
            if ui
                .add_enabled(length > 1, egui::Button::new("下一项"))
                .on_hover_text("→ 下一项    End 最后一项")
                .clicked()
            {
                target_index = Some((self.index + 1) % length);
            }
            ui.separator();
            if let Some(check) = files.as_mut().and_then(|files| files.draw_check.as_mut()) {
                check.toggle(ui);
            }
            if let Some(files) = &mut files
                && files.is_text(self.index)
            {
                files.text_toolbar(ui, self.index, save, &mut self.notice);
                save = false;
                return;
            }
            if files.is_some() && frame.original.is_none() {
                save = false;
                return;
            }
            if let Some(info) = media {
                ui.label(info.label());
            }
            if media.is_none_or(|i| i.video) {
                ui.label(format!("{width} × {height}"));
            }
            reset = ui.button("适应").clicked();
            if media.is_none() {
                let enabled = Self::within_budget([width, height]);
                pixels = ui
                    .add_enabled(enabled, egui::Button::new("1:1").selected(self.actual_size))
                    .on_hover_text("实际像素  1    原图一个像素对应屏幕一个物理像素")
                    .on_disabled_hover_text("原图展开后超过 256 MiB")
                    .clicked()
                    || (enabled
                        && ctx.input(|i| i.modifiers.is_none() && i.key_pressed(Key::Num1)));
            }
            save |= ui
                .add_enabled(
                    frame.original.is_some(),
                    egui::Button::new(if media.is_some() {
                        "保存原文件"
                    } else {
                        "保存原图"
                    }),
                )
                .clicked();
            if let Some(source) = &frame.original
                && crate::graph::metadata_format(source.extension)
                && ui
                    .button("打开工作流")
                    .on_hover_text("从当前媒体恢复到新标签，不执行任务")
                    .clicked()
            {
                open = Some(ViewerAction::Workflow(source.clone()));
            }
            if let Some(source) = &frame.original
                && source.extension == "png"
                && ui
                    .button("打开执行图")
                    .on_hover_text(
                        "从 PNG 的 prompt 恢复当时提交的参数和连线，自动排版到新标签，不执行任务",
                    )
                    .clicked()
            {
                open = Some(ViewerAction::Execution(source.clone()));
            }
            // 采样中间帧只有缩略图，动图和视频也不能悄悄退化成封面上传。
            if let Some(still) = frame.still() {
                let enabled = Self::within_budget(still.source.size);
                copy = ui
                    .add_enabled(enabled, egui::Button::new("复制图片"))
                    .on_hover_text("Ctrl+C  复制原始尺寸的图片像素，不含工作流和文件元数据")
                    .on_disabled_hover_text("原图展开后超过 256 MiB")
                    .clicked()
                    || (enabled && Self::copy_shortcut(&ctx));
                ui.add_enabled_ui(upload_server.is_some(), |ui| {
                    ui.menu_button("用作输入", |ui| {
                        ui.weak(format!("上传原图至 {}", upload_server.unwrap_or_default()));
                        ui.weak("包含图片内的工作流和元数据，不会运行任务");
                        ui.separator();
                        let dest = if ui.button("上传并新建 LoadImage").clicked() {
                            Some(Destination::New)
                        } else if ui
                            .add_enabled(
                                replace_id.is_some(),
                                egui::Button::new(replace_id.map_or_else(
                                    || "替换选中图像".to_owned(),
                                    |id| format!("上传并替换 #{id}"),
                                )),
                            )
                            .on_disabled_hover_text("请单选一个图像输入未接线的 LoadImage")
                            .clicked()
                        {
                            Some(Destination::Selected)
                        } else {
                            None
                        };
                        if let Some(dest) = dest {
                            open = Some(ViewerAction::Upload(still, dest));
                            ui.close();
                        }
                    })
                    .response
                    .on_disabled_hover_text("请连接后端并等待当前请求结束");
                });
            }
        });
        if exit {
            self.close();
            ctx.request_repaint();
            return None;
        }
        if let Some(check) = files.as_mut().and_then(|files| files.draw_check.as_mut()) {
            check.show(ui);
        }
        if reset {
            self.reset_view();
            self.history_fit = files.is_some();
        } else if pixels && let Err(err) = self.actual_size() {
            self.notice = err.to_string();
        }
        if save {
            self.export();
        }
        if copy {
            self.copy_image = self.nodes[&self.current][self.index].original.clone();
            self.notice = "正在读取原图以复制…".into();
        }
        if node != self.current {
            target_index = Some(0);
        }
        // 已在首尾时仍将缩略图滚回可见区，保留当前的播放位置、放大倍率和选择。
        if let Some(index) = target_index
            && (node != self.current || index != self.index)
        {
            self.turn_page(node, index, files.as_deref_mut());
            ctx.request_repaint();
        }
        // 优先复用已有全尺寸像素，解码回执到达时再检查一次，避免另等一帧。
        self.copy_ready(&ctx);
        self.detail(&ctx, files.as_deref_mut());
        self.copy_ready(&ctx);
        let batch = &self.nodes[&self.current];
        let controls = if self.player.is_some() { 48. } else { 0. };
        let height =
            (ui.available_height() - controls - if batch.len() > 1 { 124. } else { 35. }).max(40.);
        // 键盘翻页会在本帧更换选中项。先按新下标分派指针，避免拖选被底层图片平移捕获。
        let reading = files
            .as_ref()
            .is_some_and(|files| files.is_text(self.index));
        let (area, res) = ui.allocate_exact_size(
            vec2(ui.available_width(), height),
            if reading {
                Sense::hover()
            } else {
                Sense::click_and_drag()
            },
        );
        let p = ui.painter_at(area);
        p.rect_filled(area, 6, C::from_rgb(18, 20, 25));
        let ppp = ctx.pixels_per_point();
        // 播放器可能显示波形或经过旋转的视频，只有静态图按文件原始像素布局。
        let frame = &batch[self.index];
        // 静图侧边按钮绘制在背景上。给后合成的 CPU 位图留下独立裁剪边界，
        // 保证放大和平移时按钮仍可见；任务占位、文字和播放器沿用原来的区域。
        let static_image = frame.original.as_ref().is_some_and(|o| o.media.is_none());
        let placeholder = files.is_some() && frame.original.is_none();
        let sides = lightbox::Sides::new(area, static_image && length > 1);
        let side_choice = sides.buttons(ui, self.index, length);
        if side_choice.is_some() {
            target_index = side_choice;
        }
        let [w, h] = if frame.original.as_ref().is_some_and(|o| o.media.is_some()) {
            self.detail.as_ref().unwrap_or(&frame.pixels).resolution()
        } else {
            frame.size()
        };
        let original = vec2(w as f32, h as f32);
        let full = fit(sides.viewport.shrink(12.), original)
            .size()
            .max(Vec2::splat(0.01));
        let mut fitted = if files.is_some() && static_image && !self.history_fit {
            // MediaLightbox 的 size-auto + max-w-[90vw] + max-h-[90vh]。
            // 还要为本地工具栏、侧边按钮和缩略图留出空间；始终按原件而非缩略图计算。
            let bounds = full.min(ctx.content_rect().size() * 0.9);
            original * (bounds.x / original.x).min(bounds.y / original.y).min(1.)
        } else {
            full
        };
        if self.actual_size {
            self.zoom = original.x / (ppp * fitted.x);
        }
        let panned = if static_image {
            self.image_gestures(ui, sides.viewport)
        } else {
            // 原件未到时不把对占位区域的操作带入新图。播放器和采样中间帧继续
            // 使用原有的平滑滚动与拖动阈值。
            self.image_pointer = Default::default();
            let scroll = ui.input(|i| i.smooth_scroll_delta().y);
            if !placeholder && !reading && res.hovered() && scroll != 0. {
                self.actual_size = false;
                let old = self.zoom;
                self.zoom = (old * (scroll * 0.003).exp()).clamp(old.min(0.2), old.max(24.));
                let at = res.hover_pos().unwrap_or(area.center()) - area.center();
                self.pan = at - (at - self.pan) * (self.zoom / old);
            }
            false
        };
        if !placeholder && res.double_clicked() && !panned {
            self.reset_view();
            self.history_fit = files.is_some();
            fitted = full;
            ctx.request_repaint();
        }
        if !static_image && !placeholder {
            self.pan += res.drag_delta();
        }
        let batch = &self.nodes[&self.current];
        let thumb = &batch[self.index].thumb;
        let img = self.detail.as_ref().unwrap_or(&batch[self.index].pixels);
        let size = if self.actual_size {
            original / ppp
        } else {
            fitted * self.zoom
        };
        let limit = ((sides.viewport.size() + size) * 0.5 - Vec2::splat(24.)).max(Vec2::ZERO);
        self.pan = self.pan.clamp(-limit, limit);
        let mut origin = area.center() + self.pan - size * 0.5;
        if self.actual_size {
            // 仅对显示位置取整，累积的拖动量仍是逻辑坐标。半像素会触发双线性混色。
            origin.x = (origin.x * ppp).round() / ppp;
            origin.y = (origin.y * ppp).round() / ppp;
        }
        let target = Rect::from_min_size(origin, size);
        if static_image && sides.close_on_mask(ui, &res, target, &mut self.mask_pressed) && !panned
        {
            self.close();
            ctx.request_repaint();
            return None;
        }
        // 切换文件会在本帧替换整个批次，因此用当前帧的元数据计算时间。
        let mut playhead = None;
        if let Some(info) = batch[self.index].original.as_ref().and_then(|o| o.media)
            && !info.video
            && let Some(player) = &mut self.player
        {
            if res.clicked()
                && let Some(at) = res.interact_pointer_pos()
                && target.contains(at)
            {
                player.seek(f64::from((at.x - target.left()) / target.width()) * info.seconds);
            }
            playhead = Some((player.position() / info.seconds) as f32);
        }
        // 播放菜单可能就在这一帧打开。等控件处理完输入再决定合成路径，
        // 否则后合成的画面会在打开菜单的第一帧盖住菜单。
        if let Some(player) = &mut self.player {
            ui.allocate_ui(vec2(ui.available_width(), 40.), |ui| player.controls(ui));
            if !player.error.is_empty() {
                self.notice = player.error.clone();
            }
        }
        let popup = egui::Popup::is_any_open(&ctx);
        if !popup {
            self.popup_video = None;
        }
        self.blit = None;
        if let Some(files) = &mut files
            && batch[self.index].original.is_none()
        {
            if reading {
                files.draw_text(ui, self.index, area);
            } else {
                files.placeholder(ui, self.index, area);
            }
        } else if popup {
            if let Some(frame) = self
                .player
                .as_ref()
                .and_then(|player| player.frame.as_ref())
            {
                PopupVideo::paint(&mut self.popup_video, &p, frame, target);
            } else {
                paint(&p.with_clip_rect(sides.viewport), thumb, target);
            }
            if let Some(fraction) = playhead {
                paint_playhead(&p, target, fraction);
            }
        } else {
            self.blit = Some(crate::blit::Blit {
                playhead,
                image: img.clone(),
                target,
                clip: sides.viewport.intersect(p.clip_rect()),
            });
        }
        let mut choice = side_choice;
        if batch.len() > 1 {
            egui::ScrollArea::horizontal()
                .max_height(84.)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (i, f) in batch.iter().enumerate() {
                            let (rect, r) = ui.allocate_exact_size(vec2(96., 68.), Sense::click());
                            if r.clicked() {
                                choice = Some(i);
                            }
                            if r.hovered() || self.index == i {
                                ui.painter().rect_stroke(
                                    rect,
                                    3,
                                    (2., BLUE),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            if target_index == Some(i) {
                                r.scroll_to_me(Some(egui::Align::Center));
                            }
                            if ui.is_rect_visible(rect) {
                                if let Some(files) = &mut files {
                                    if files.is_text(i) {
                                        files.paint_document(ui.painter(), rect, i);
                                        r.on_hover_text(files.caption(i));
                                        continue;
                                    }
                                    files.visible(i);
                                }
                                paint(
                                    ui.painter(),
                                    &f.thumb,
                                    fit(rect.shrink(4.), f.thumb.resolution_vec2()),
                                );
                            }
                        }
                    });
                });
        }
        // 与键盘导航一致，重复点击当前缩略图保留位置、静音、倍速及缩放。
        if let Some(i) = choice
            && i != self.index
        {
            self.turn_page(self.current.clone(), i, files);
            ctx.request_repaint();
        }
        ui.horizontal(|ui| {
            if reading {
                ui.weak("拖动选择文字    Ctrl+C 复制选区    左右键切换输出");
            } else if playhead.is_some() {
                ui.weak("空格播放或暂停    点击波形定位    滚轮缩放    左右键切换文件");
            } else if self.player.is_some() {
                ui.weak("空格播放或暂停    拖动进度条定位    滚轮缩放    左右键切换文件");
            } else if static_image {
                ui.weak("1 实际像素    滚轮缩放    左键或中键拖动平移    双击复位    ← → 切图");
            } else {
                ui.weak("1 实际像素    滚轮缩放    拖动平移    双击复位    左右键切图");
            }
            if self.pending.is_some() {
                ui.label("载入高清预览…");
            }
            ui.colored_label(BLUE, &self.notice);
        });
        open
    }
}

// 比较视图只保存两个批次的边界和当前选择，原图及 CPU 缩略图仍由图库统一释放。
// 单线程 UI 通过共享 Gallery 绘制；Cell 不持有工作流数据，不产生撤销记录。
pub struct Comparison {
    counts: [usize; 2],
    pub split: std::cell::Cell<f32>,
    pub selected: std::cell::Cell<[usize; 2]>,
}

impl Gallery {
    pub fn compared(&mut self, id: String, a: usize, b: usize) {
        if a + b > 0
            && self
                .nodes
                .get(&id)
                .is_some_and(|items| items.len() == a + b)
        {
            self.comparisons.insert(
                id,
                Comparison {
                    counts: [a, b],
                    split: std::cell::Cell::new(0.5),
                    selected: Default::default(),
                },
            );
        }
    }
}

impl Comparison {
    /// A 覆盖左侧，B 作底图。两者独立等比缩放，裁剪只改变可见范围，不拉伸图像。
    pub fn paint(
        &self,
        frames: &[Frame],
        p: &Painter,
        mut area: Rect,
        pointer: Pos2,
        clicked: bool,
        z: f32,
    ) {
        let mut selection = self.selected.get();
        p.rect_filled(area, 4, C::from_rgb(23, 25, 30));
        if self.counts.iter().any(|&n| n > 1) && area.height() > 56. * z {
            let top = area.top();
            area.min.y += 26. * z;
            for (i, &count) in self.counts.iter().enumerate() {
                if count < 2 {
                    continue;
                }
                let x = area.left() + area.width() * (0.25 + 0.5 * i as f32);
                let center = pos2(x, top + 12. * z);
                let name = if i == 0 { "A" } else { "B" };
                let font = crate::canvas::zoom_font((11. * z).clamp(5., 44.), p.pixels_per_point());
                p.text(
                    center,
                    egui::Align2::CENTER_CENTER,
                    format!("{name}  {} / {count}", selection[i] + 1),
                    font.clone(),
                    C::WHITE,
                );
                for sign in [-1., 1.] {
                    let at = center + vec2(sign * area.width() * 0.185, 0.);
                    let button = Rect::from_center_size(at, vec2(22., 21.) * z);
                    let next = selection[i] as isize + sign as isize;
                    let active = (0..count as isize).contains(&next);
                    if active && button.contains(pointer) {
                        p.rect_filled(button, 4, BLUE);
                        if clicked {
                            selection[i] = next as usize;
                        }
                    }
                    // 使用几何箭头，避免不同 Windows 字体将翻页按钮画成方框。
                    let color = if active { C::WHITE } else { C::from_gray(93) };
                    for dy in [-4., 4.] {
                        p.line_segment(
                            [at + vec2(2. * sign, 0.) * z, at + vec2(-2. * sign, dy) * z],
                            (1.5, color),
                        );
                    }
                }
            }
            self.selected.set(selection);
        }
        let both = self.counts.iter().all(|&c| c > 0);
        if both && area.contains(pointer) {
            self.split.set((pointer.x - area.left()) / area.width());
        }
        let x = area.left() + area.width() * self.split.get();
        for i in [1, 0] {
            if self.counts[i] == 0 {
                continue;
            }
            let index = selection[i] + if i == 1 { self.counts[0] } else { 0 };
            let Some(frame) = frames.get(index) else {
                continue;
            };
            let mut clip = area;
            if i == 0 && both {
                clip.max.x = x;
            }
            let dst = fit(area, frame.thumb.resolution_vec2());
            paint(&p.with_clip_rect(clip), &frame.thumb, dst);
        }
        if both {
            let center = pos2(x, area.center().y);
            let clipped = p.with_clip_rect(area);
            clipped.line_segment(
                [pos2(x, area.top()), pos2(x, area.bottom())],
                (1.5, C::WHITE),
            );
            clipped.circle_filled(center, 9. * z, C::from_black_alpha(185));
            clipped.circle_stroke(center, 9. * z, (1., C::WHITE));
            for sign in [-1., 1.] {
                let side = center + vec2(4. * sign, 0.) * z;
                for dy in [-2.5, 2.5] {
                    clipped.line_segment([side, side + vec2(-2. * sign, dy) * z], (1.1, C::WHITE));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(color: [u8; 4]) -> Vec<u8> {
        let source = image::RgbaImage::from_pixel(1234, 120, image::Rgba(color));
        let mut bytes = std::io::Cursor::new(Vec::new());
        source
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }
    /// 同一窗口跨显示器，画面有奇数边长和小数平移。逐像素检查合成后的棋盘格，
    /// 确保没有因 UI 缩放被再次插值。这里只用不透明颜色，避免混入背景影响判断。
    #[test]
    fn pixels_follow_monitor_and_pan() -> Result<()> {
        let ctx = Context::default();
        let mut g = Gallery::default();
        let mut img = egui::ColorImage::filled([257, 97], C::BLUE);
        for (i, pixel) in img.pixels_mut().iter_mut().enumerate() {
            if i % 2 == 0 {
                *pixel = C::RED;
            }
        }
        g.live(&ctx, "1".into(), img);
        g.latest();
        for dpi in [1., 1.25, 1.5, 1.75, 2.] {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1140., 340.))),
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(dpi);
            if dpi == 1. {
                input.events.push(egui::Event::Key {
                    key: Key::Num1,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            } else {
                g.pan = vec2(-16.7, 5.17);
            }
            ctx.run_ui(input, |ui| {
                g.show(ui, None, None);
            })
            .textures_delta
            .clear();
            assert!(g.actual_size);
            let b = g.blit.take().unwrap();
            let origin = b.target.min.to_vec2() * dpi;
            assert!((origin - origin.round()).length() < 0.001);
            let stride = (1140. * dpi) as usize;
            let mut dst = vec![[0u8; 4]; stride * (340. * dpi) as usize];
            b.composite(&mut dst, stride, dpi);
            for (i, color) in b.image.pixels().iter().enumerate() {
                let y = origin.y.round() as usize + i / 257;
                let x = origin.x.round() as usize + i % 257;
                assert_eq!(dst[y * stride + x], color.to_array(), "dpi={dpi} pixel={i}");
            }
        }
        g.close();
        assert!(!g.actual_size);
        Ok(())
    }

    #[test]
    fn actual_size_supersedes_pending_thumbnail_and_releases_on_fit() -> Result<()> {
        let ctx = Context::default();
        let mut g = Gallery::default();
        let mut buf = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(5001, 17, image::Rgba([7, 9, 11, 255]))
            .write_to(&mut buf, image::ImageFormat::Png)?;
        let (thumb, size) = backend::decode_scaled(buf.get_ref(), 128)?;
        g.insert(
            &ctx,
            "1".into(),
            thumb,
            Some(Original::store(buf.get_ref(), size)?),
            false,
        );
        g.latest();
        g.detail(&ctx, None);
        assert_eq!(g.pending.as_ref().unwrap().edge, 4096);
        g.actual_size()?;
        for _ in 0..400 {
            g.detail(&ctx, None);
            if g.detail.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let detail = g.detail.as_ref().unwrap();
        assert_eq!(detail.resolution(), size);
        let weak = Arc::downgrade(detail);
        g.reset_view();
        assert!(weak.upgrade().is_none());
        assert!(!g.actual_size && !g.full_detail);
        g.prepare_pixels()?;
        assert_eq!(g.detail.as_ref().unwrap().resolution(), size);
        assert!(!Gallery::within_budget([8193, 8192]));
        Ok(())
    }

    #[test]
    fn viewer_batch_home_end_wrap_and_keep_view() {
        let ctx = Context::default();
        let mut g = Gallery::default();
        for i in 0..24 {
            g.insert(
                &ctx,
                "1".into(),
                egui::ColorImage::filled([16, 12], C::BLUE),
                None,
                i > 0,
            );
        }
        g.open("1", 7);
        let press = |g: &mut Gallery, keys: &[Key], modifiers| {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 600.))),
                ..Default::default()
            };
            for key in keys {
                for pressed in [true, false] {
                    input.events.push(egui::Event::Key {
                        key: *key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers,
                    });
                }
            }
            ctx.run_ui(input, |ui| {
                g.show(ui, None, None);
            })
            .textures_delta
            .clear();
        };
        press(&mut g, &[Key::End], egui::Modifiers::NONE);
        assert_eq!(g.index, 23);
        g.zoom = 2.;
        press(&mut g, &[Key::End], egui::Modifiers::NONE);
        press(&mut g, &[Key::Home], egui::Modifiers::COMMAND);
        assert_eq!((g.index, g.zoom), (23, 2.));
        press(&mut g, &[Key::ArrowRight], egui::Modifiers::NONE);
        assert_eq!((g.index, g.zoom), (0, 1.));
        press(&mut g, &[Key::ArrowLeft], egui::Modifiers::NONE);
        assert_eq!(g.index, 23);
        press(&mut g, &[Key::Home, Key::ArrowRight], egui::Modifiers::NONE);
        assert_eq!(g.index, 1);
        press(&mut g, &[Key::Home], egui::Modifiers::NONE);
        assert_eq!(g.index, 0);
        g.nodes.get_mut("1").unwrap().truncate(1);
        g.zoom = 3.;
        press(&mut g, &[Key::End, Key::ArrowRight], egui::Modifiers::NONE);
        assert_eq!((g.index, g.zoom), (0, 3.));
    }

    /// 使用已有的合成测试视频。暂停在非首帧，保证封面、解码帧和静态邻项
    /// 三者可区分。与历史查看器共用 show_inner，不打开声卡或网络连接。
    #[test]
    fn viewer_popup_video_and_thumbnail_reselection() -> Result<()> {
        let ctx = Context::default();
        let mut g = Gallery::default();
        let clip = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/timing.mp4");
        let (poster, source) = crate::media::read("timing.mp4", std::fs::File::open(clip)?)?;
        g.insert(&ctx, "1".into(), poster, Some(source), false);
        g.insert(
            &ctx,
            "1".into(),
            egui::ColorImage::filled([4, 4], C::BLUE),
            None,
            true,
        );
        g.open("1", 0);
        g.zoom = 1.5;
        let source = g.nodes["1"][0].original.clone().unwrap();
        let mut player = crate::media::Player::new(source, 640);
        player.playing = false;
        player.seek(0.6);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while player.frame.is_none() {
            player.update(&ctx);
            assert!(player.error.is_empty(), "{}", player.error);
            assert!(std::time::Instant::now() < deadline, "定位超时");
            std::thread::sleep(Duration::from_millis(2));
        }
        g.player = Some(player);
        let draw = |gallery: &mut Gallery, popup: bool, events| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1140., 640.))),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                if popup {
                    egui::Popup::open_id(&ctx, egui::Id::unique("viewer-test"));
                } else {
                    egui::Popup::close_all(&ctx);
                }
                gallery.show(ui, None, None);
            })
        };
        let mut opened = draw(&mut g, true, vec![]);
        let id = g.popup_video.as_ref().unwrap().texture.id();
        assert!(g.blit.is_none());
        assert_ne!(id, g.nodes["1"][0].thumb.id());
        assert!(opened.shapes.iter().any(|s| s.shape.texture_id() == id));
        let egui::ImageData::Color(image) = &opened.textures_delta.set[&id][0].image;
        assert!(Arc::ptr_eq(image, g.detail.as_ref().unwrap()));
        opened.textures_delta.clear();

        let mut paused = draw(&mut g, true, vec![]);
        assert!(!paused.textures_delta.set.contains_key(&id));
        paused.textures_delta.clear();
        // 模拟下一张已交付的画面，不依赖测试机速度或播放时钟。
        let next = Arc::new(egui::ColorImage::filled([16, 8], C::GREEN));
        g.player.as_mut().unwrap().frame = Some(next.clone());
        let mut updated = draw(&mut g, true, vec![]);
        let egui::ImageData::Color(image) = &updated.textures_delta.set[&id][0].image;
        assert!(Arc::ptr_eq(image, &next));
        updated.textures_delta.clear();
        let mut closed = draw(&mut g, false, vec![]);
        assert!(closed.textures_delta.free.contains(&id));
        assert!(g.popup_video.is_none());
        assert!(Arc::ptr_eq(&g.blit.as_ref().unwrap().image, &next));
        closed.textures_delta.clear();

        // 从实际绘制的缩略图取鼠标坐标，先点当前项，再点相邻项。
        for index in [0, 1] {
            let mut out = draw(&mut g, false, vec![]);
            let thumb = g.nodes["1"][index].thumb.id();
            let pos = out
                .shapes
                .iter()
                .find(|s| s.shape.texture_id() == thumb)
                .unwrap()
                .shape
                .visual_bounding_rect()
                .center();
            out.textures_delta.clear();
            for pressed in [true, false] {
                draw(
                    &mut g,
                    false,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                )
                .textures_delta
                .clear();
            }
            assert_eq!(g.index, index);
            if index == 0 {
                let player = g.player.as_ref().unwrap();
                assert!(!player.playing && player.position() == 0.6 && g.zoom == 1.5);
            } else {
                assert!(g.player.is_none() && g.zoom == 1.);
            }
        }
        Ok(())
    }

    #[test]
    fn viewer_popup_playhead_uses_full_waveform_before_clipping() {
        let ctx = Context::default();
        let target = Rect::from_min_size(pos2(-40., 30.), vec2(200., 60.));
        let clip = Rect::from_min_size(pos2(40., 40.), vec2(80., 20.));
        let mut out = ctx.run_ui(Default::default(), |ui| {
            paint_playhead(&ui.painter_at(clip), target, 0.5);
        });
        let (line, visible) = out
            .shapes
            .iter()
            .find_map(|s| {
                if let egui::Shape::Rect(rect) = &s.shape
                    && rect.fill == C::from_rgb(255, 192, 94)
                {
                    return Some((rect.rect, s.clip_rect));
                }
                None
            })
            .unwrap();
        assert_eq!(line, Rect::from_min_size(pos2(60., 30.), vec2(2., 60.)));
        assert_eq!(visible, clip);
        out.textures_delta.clear();
    }

    /// 旧结果消失时可能仍有另一支图片，或只剩输入文件。模拟工具栏再次打开并绘制，
    /// 校验保留下来的索引确实能取到图片，而不只是查看器的打开标志。
    #[test]
    fn viewer_reopens_after_text_only_branch() {
        let ctx = Context::default();
        let mut g = Gallery::default();
        let image = || egui::ColorImage::filled([16, 12], C::BLUE);
        g.input(&ctx, "one", image());
        g.input(&ctx, "two", image());
        g.insert(&ctx, "1".into(), image(), None, false);
        g.insert(&ctx, "9".into(), image(), None, false);
        g.input(&ctx, "two", image());
        g.insert(&ctx, "2:3".into(), image(), None, false);
        g.insert(&ctx, "2:3".into(), image(), None, true);
        g.open("2:3", 1);
        g.begin_branch(&["2:3".to_owned()].into());
        g.text.insert("2:3".into(), "只有文字".into());
        assert!(!g.opened);
        g.latest();
        ctx.run_ui(Default::default(), |ui| {
            g.show(ui, None, None);
        })
        .textures_delta
        .clear();
        assert_eq!(g.test_opened(), Some(("9", 0)));
        g.begin_run();
        g.latest();
        ctx.run_ui(Default::default(), |ui| {
            g.show(ui, None, None);
        })
        .textures_delta
        .clear();
        assert_eq!(g.test_opened(), Some((input_key("two").as_str(), 0)));
        g.clear_media();
        g.latest();
        assert!(!g.opened);
    }

    /// 模拟完成与切换交错。后台任务在另一节点的采样预览打开后才返回大图。
    /// 无需等下一次大图请求，也应释放旧文件，且不能污染当前帧。
    #[test]
    fn viewer_reaps_obsolete_decode_on_live_frame() -> Result<()> {
        let ctx = Context::default();
        let mut g = Gallery::default();
        let thumb = || egui::ColorImage::filled([16, 12], C::BLUE);
        let old = Original::store(&fixture([255, 0, 0, 255]), [1234, 120])?;
        let path = old.path.to_path_buf();
        g.insert(&ctx, "old".into(), thumb(), Some(old), false);
        let (tx, rx) = mpsc::channel();
        g.pending = Some(Pending {
            edge: 4096,
            source: g.nodes["old"][0].original.clone().unwrap(),
            rx,
        });
        g.live(&ctx, "current".into(), thumb());
        g.open("current", 0);
        g.zoom = 2.;
        g.begin_branch(&["old".to_owned()].into());
        g.detail(&ctx, None);
        assert!(g.pending.is_some() && path.exists());
        tx.send(Ok(egui::ColorImage::filled([1234, 120], C::RED)))
            .unwrap();
        g.detail(&ctx, None);
        assert!(g.pending.is_none() && g.detail.is_none() && !path.exists());
        assert_eq!(g.zoom, 2.);
        assert_eq!(g.test_opened(), Some(("current", 0)));
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        Ok(())
    }

    #[test]
    fn original_bytes_survive_and_cache_is_released() {
        let data = fixture([40, 80, 200, 103]);
        let source = Original::store(&data, [1234, 120]).unwrap();
        let tmp = source.path.to_path_buf();
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("原图.png");
        source.save(&dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        assert!(source.save(&dest.with_extension("jpg")).is_err());
        drop(source);
        assert!(!tmp.exists());
    }

    #[test]
    fn replacement_during_detail_decode() {
        let ctx = Context::default();
        let mut g = Gallery::default();
        for color in [[1, 2, 3, 255], [5, 6, 7, 255]] {
            let data = fixture(color);
            let (thumb, size) = backend::decode_scaled(&data, 128).unwrap();
            let source = Original::store(&data, size).unwrap();
            g.insert(&ctx, "2:6".into(), thumb, Some(source), false);
            g.open("2:6", 0);
            g.detail(&ctx, None);
        }
        for _ in 0..250 {
            g.detail(&ctx, None);
            if g.detail.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let detail = g.detail.unwrap();
        assert_eq!(detail.resolution(), [1234, 120]);
        assert_eq!(detail.pixels()[0].to_array(), [5, 6, 7, 255]);
        assert_eq!(g.nodes["2:6"].len(), 1);
    }
}

/// 采样更新期间保持缩放和平移。切换到另一个节点仍走普通选择逻辑。
#[test]
fn live_frame_preserves_viewer_transform() {
    let ctx = Context::default();
    let mut gallery = Gallery::default();
    let pixels = egui::ColorImage::filled([12, 8], egui::Color32::WHITE);
    assert!(gallery.live(&ctx, "3".into(), pixels.clone()));
    gallery.open("3", 0);
    gallery.zoom = 3.0;
    gallery.pan = vec2(61., -29.);
    let thumb = gallery.nodes["3"][0].thumb.id();
    assert!(!gallery.live(&ctx, "3".into(), pixels));
    assert_eq!(gallery.nodes["3"][0].thumb.id(), thumb);
    assert_eq!(gallery.zoom, 3.0);
    assert_eq!(gallery.pan, vec2(61., -29.));
    ctx.run_ui(Default::default(), |_| {})
        .textures_delta
        .clear();
}

#[cfg(test)]
impl Gallery {
    pub(crate) fn test_opened(&self) -> Option<(&str, usize)> {
        self.opened.then_some((&self.current, self.index))
    }
}
