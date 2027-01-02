//! 历史任务的只读文档。详情里的 text 已经是字符串，SaveText 文件按选中项从
//! /view 读取。保留原始 UTF-8 字节，Markdown、JSON 和 CSV 都不解析或执行。
use super::*;

const LIMIT: u64 = 8 << 20;
const PAGE_CHARS: usize = 12_000;

/// 换页只影响排版预算，复制和另存仍使用未拆分的正文。切分位置总在 UTF-8 边界，
/// 正常优先在换行处切分。巨大单行 JSON 也不能一次创建数百万个字形。
struct Document {
    body: Arc<str>,
    starts: Vec<usize>,
    chars: usize,
    page: usize,
}

impl Document {
    fn new(body: Arc<str>) -> Self {
        let mut starts = vec![0];
        let mut chars = 0;
        let mut start = 0;
        let mut lines = 0;
        for (i, ch) in body.char_indices() {
            chars += 1;
            lines += usize::from(ch == '\n');
            let n = chars - start;
            let next = i + ch.len_utf8();
            if next < body.len()
                && (n >= PAGE_CHARS && (ch != '\r' || n > PAGE_CHARS)
                    || ch == '\n' && (lines >= 400 || n >= PAGE_CHARS * 3 / 4))
            {
                starts.push(next);
                start = chars;
                lines = 0;
            }
        }
        Self {
            body,
            starts,
            chars,
            page: 0,
        }
    }

    fn load(asset: &Asset) -> Result<Self> {
        let body = match &asset.kind {
            Kind::Inline { body, .. } => body.clone(),
            Kind::Document => {
                // 只读构造好的同服务 URL。限制实际读取量，即使后端没有 Content-Length。
                let bytes = backend::media_request(backend::http().get(&asset.url), &asset.owner)
                    .call()?
                    .body_mut()
                    .with_config()
                    .limit(LIMIT)
                    .read_to_vec()
                    .context("读取文本失败，单个文件上限为 8 MiB")?;
                Arc::from(String::from_utf8(bytes).context("文件不是 UTF-8 文本")?)
            }
            _ => anyhow::bail!("当前项不是文本"),
        };
        Ok(Self::new(body))
    }

    fn current(&self) -> &str {
        let end = self
            .starts
            .get(self.page + 1)
            .copied()
            .unwrap_or(self.body.len());
        &self.body[self.starts[self.page]..end]
    }

    /// 选取路径后才写盘，默认名不使用后端提供的路径。保留 BOM、换行和 JSON 缩进。
    fn save(&self, path: &Path, ext: &str) -> Result<()> {
        ensure!(
            path.extension()
                .is_some_and(|v| v.eq_ignore_ascii_case(ext)),
            "请使用 .{ext} 扩展名"
        );
        let mut file = NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
        file.write_all(self.body.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Reader {
    pending: Option<Pending<Document>>,
    current: Option<(usize, Document)>,
    pub(super) drawn: usize,
    // 仅 --probe-hidden 驱动自动翻页，统计真正排版的页及滚动区实际接受的偏移。
    probe_time: Option<f32>,
    pub(super) visits: std::collections::BTreeSet<(usize, usize)>,
    pub(super) max_scroll: f32,
    #[cfg(test)]
    copy_hit: Option<Pos2>,
    #[cfg(test)]
    next_hit: Option<Pos2>,
}

impl Reader {
    pub(super) fn load_now(&mut self, index: usize, asset: &Asset) -> Result<()> {
        self.current = Some((index, Document::load(asset)?));
        Ok(())
    }

    /// 快速翻页只保留一份文件正文和一个在途请求。迟到的文件不能覆盖新选中的内容，
    /// 即使同一批次有多个同名文件。网络失败允许用户手动重试。
    pub(super) fn poll(&mut self, ctx: &Context, index: usize, slot: &mut Slot) {
        if self.current.as_ref().is_some_and(|(i, _)| *i != index) {
            self.current = None;
        }
        if let Some((i, result)) = receive(&mut self.pending)
            && i == index
        {
            match result {
                Ok(doc) => self.current = Some((i, doc)),
                Err(e) => slot.failure = Some(format!("{e:#}")),
            }
        }
        if self.pending.is_none()
            && self.current.is_none()
            && slot.failure.is_none()
            && slot.asset.textual()
        {
            let asset = slot.asset.clone();
            self.pending = Some((index, worker(move || Document::load(&asset))));
        }
        if self.pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }
}

impl History {
    pub(crate) fn animate(&mut self, seconds: f32) {
        self.gallery.animate(seconds);
        if let Some(files) = &mut self.files {
            files.reader.probe_time = Some(seconds);
        }
    }
}

impl Files {
    /// 混合任务的缩略图带文件类型和节点号。很长的子图路径只在悬停时展开。
    pub(in crate::gallery) fn paint_document(&self, p: &Painter, rect: Rect, index: usize) {
        let item = &self.slots[index].asset;
        let label = item
            .name
            .rsplit_once('.')
            .map_or_else(|| "文本".into(), |(_, ext)| ext.to_ascii_uppercase());
        let painter = p.with_clip_rect(p.clip_rect().intersect(rect.shrink(4.)));
        painter.rect_filled(rect.shrink(5.), 4., C::from_rgb(37, 44, 56));
        painter.text(
            rect.center() - vec2(0., 9.),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(15.),
            C::from_rgb(170, 210, 248),
        );
        painter.text(
            rect.center() + vec2(0., 10.),
            egui::Align2::CENTER_CENTER,
            format!("#{}", item.node),
            egui::FontId::proportional(12.),
            C::from_gray(191),
        );
    }

    pub(in crate::gallery) fn is_text(&self, index: usize) -> bool {
        self.slots[index].asset.textual()
    }

    /// 文本页没有任何图片控件。列表摘要已截断时只允许复制可见摘要，避免把缺尾
    /// 的文本标为全文，尤其是不能将不完整 JSON 当成服务端原文件导出。
    pub(in crate::gallery) fn text_toolbar(
        &mut self,
        ui: &mut Ui,
        index: usize,
        save: bool,
        notice: &mut String,
    ) {
        let asset = &self.slots[index].asset;
        let Some((_, doc)) = self.reader.current.as_mut().filter(|(i, _)| *i == index) else {
            return;
        };
        if let Some(time) = self.reader.probe_time {
            doc.page = time as usize % doc.starts.len();
        }
        let partial = matches!(asset.kind, Kind::Inline { partial: true, .. });
        ui.label(format!("{} 字符", doc.chars));
        let copy = ui.button(if partial {
            "复制摘要"
        } else {
            "复制全文"
        });
        #[cfg(test)]
        {
            self.reader.copy_hit = Some(copy.rect.center());
        }
        if copy.clicked() {
            ui.ctx().copy_text(doc.body.to_string());
            *notice = if partial {
                "已复制摘要"
            } else {
                "已复制全文"
            }
            .into();
        }
        if partial {
            ui.colored_label(C::LIGHT_YELLOW, "详情不可用，摘要已截断");
        } else if ui.button("保存文本").clicked() || save {
            let ext = asset.name.rsplit_once('.').map_or("txt", |(_, e)| e);
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("文本", &[ext])
                .set_file_name(format!("ComfyUI_{:05}.{ext}", index + 1))
                .save_file()
            {
                *notice = match doc.save(&path, ext) {
                    Ok(()) => "文本已保存".into(),
                    Err(e) => e.to_string(),
                };
            }
        }
        let pages = doc.starts.len();
        if pages > 1 {
            ui.separator();
            if ui
                .add_enabled(doc.page > 0, egui::Button::new("上一页"))
                .clicked()
            {
                doc.page -= 1;
            }
            ui.label(format!("第 {} / {pages} 页", doc.page + 1));
            let next = ui.add_enabled(doc.page + 1 < pages, egui::Button::new("下一页"));
            #[cfg(test)]
            {
                self.reader.next_hit = Some(next.rect.center());
            }
            if next.clicked() {
                doc.page += 1;
            }
        }
    }

    pub(in crate::gallery) fn draw_text(&mut self, ui: &mut Ui, index: usize, area: Rect) {
        let Some((_, doc)) = self.reader.current.as_ref().filter(|(i, _)| *i == index) else {
            self.placeholder(ui, index, area);
            return;
        };
        let bounds = area.shrink(14.);
        if !bounds.is_positive() {
            return;
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(bounds), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(bounds));
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(("output-text", index, doc.page))
                .auto_shrink([false, false]);
            if let Some(time) = self.reader.probe_time {
                scroll = scroll.vertical_scroll_offset(time.fract() * 8400.);
                self.reader.visits.insert((index, doc.page));
            }
            let output = scroll.show(ui, |ui| {
                if doc.body.is_empty() {
                    ui.weak("空文本");
                } else {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(doc.current())
                                .size(16.)
                                .color(C::from_gray(226)),
                        )
                        .wrap()
                        .selectable(true),
                    );
                }
            });
            self.reader.max_scroll = self.reader.max_scroll.max(output.state.clamped_offset().y);
        });
        self.reader.drawn += 1;
    }
}

#[cfg(test)]
impl History {
    pub(crate) fn page_state(&self) -> Option<(usize, Pos2)> {
        let reader = &self.files.as_ref()?.reader;
        Some((reader.current.as_ref()?.1.page, reader.next_hit?))
    }
    pub(crate) fn text_ready(&self, index: usize, expected: &str) -> Result<Option<Pos2>> {
        let Some(files) = &self.files else {
            return Ok(None);
        };
        let Some((i, doc)) = &files.reader.current else {
            return Ok(None);
        };
        ensure!(
            *i == index && self.gallery.index == index && &*doc.body == expected && !files.fallback,
            "任务文本或选中项不同"
        );
        Ok(files.reader.copy_hit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn history_text_raw_and_files() {
        let base = "http://127.0.0.1:18199";
        let raw = Asset::outputs(
            base,
            &json!({"3:5":{"text":[""]},"5":{"text":[["段落","标记"], "末尾"]}}),
        );
        assert_eq!(raw.len(), 3);
        let bodies = raw
            .iter()
            .map(|v| Document::load(v).unwrap().body.to_string())
            .collect::<Vec<_>>();
        assert_eq!(bodies, ["段落", "末尾", ""]);
        let files = Asset::outputs(
            base,
            &json!({"6":{"text":["重复项"],"files":[
            {"filename":"a+#.JSON","type":"output","url":"https://invalid.example"},
            {"filename":"file.csv","type":"temp"},{"filename":"a.txt","type":"other"},
            {"filename":"a.html"}]}}),
        );
        assert_eq!(files.len(), 2);
        assert!(
            files[0].url.starts_with("http://127.0.0.1:18199/view?")
                && files[0].url.contains("%2B%23")
        );
        assert!(files.iter().all(Asset::textual));
        let preview = Asset::read(
            base,
            "6",
            &json!({"mediaType":"text","content":"……","truncated":true}),
        )
        .unwrap();
        assert!(
            matches!(preview.kind, Kind::Inline { partial: true, .. }) && preview.url.is_empty()
        );
    }

    #[test]
    fn history_text_late_reply_never_replaces_selection() {
        let ctx = Context::default();
        let (tx, rx) = mpsc::channel();
        let mut reader = Reader {
            pending: Some((0, rx)),
            ..Default::default()
        };
        let mut slot = Slot {
            asset: Asset::inline("5", "第二个结果", false),
            thumbnail: false,
            failure: None,
        };
        reader.load_now(1, &slot.asset).unwrap();
        tx.send(Ok(Document::new("过期的结果".into()))).unwrap();
        reader.poll(&ctx, 1, &mut slot);
        assert!(reader.pending.is_none() && slot.failure.is_none());
        let (index, doc) = reader.current.as_ref().unwrap();
        assert_eq!((*index, doc.current()), (1, "第二个结果"));
    }

    #[test]
    fn history_text_truncated_fallback_is_labeled() {
        let ctx = Context::default();
        let item = Asset::inline("9", "摘要", true);
        // 模拟详情读取失败，不访问网络。保留真实任务查看器的回退和 UI 路径。
        let (tx, rx) = mpsc::channel();
        tx.send(Err(anyhow::anyhow!("服务不提供详情"))).unwrap();
        let mut viewer = History {
            gallery: Gallery {
                opened: true,
                ..Default::default()
            },
            id: "id".into(),
            base: String::new(),
            initial: item,
            manifest: Some(rx),
            files: None,
        };
        let mut labels = String::new();
        for _ in 0..40 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1300., 700.))),
                    ..Default::default()
                },
                |ui| {
                    viewer.show(ui, None, None);
                },
            );
            output.textures_delta.clear();
            for shape in &output.shapes {
                if let egui::Shape::Text(label) = &shape.shape {
                    labels.push_str(label.galley.text());
                }
            }
            if labels.contains("摘要已截断") {
                break;
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        assert!(viewer.files.as_ref().unwrap().fallback);
        assert!(labels.contains("摘要已截断") && labels.contains("复制摘要"));
        assert!(!labels.contains("复制全文") && !labels.contains("保存文本"));
    }

    #[test]
    fn history_text_pages_and_original_bytes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("example.txt");
        for body in [
            String::new(),
            "🚀界".repeat(20001),
            "\r\n".repeat(4096),
            "\r".repeat(50000),
            "\u{feff}文\n\n结尾 \r\n".repeat(1300),
        ] {
            let mut doc = Document::new(body.as_str().into());
            let mut rebuilt = String::new();
            for i in 0..doc.starts.len() {
                doc.page = i;
                let part = doc.current();
                assert!(part.chars().count() <= PAGE_CHARS + 1);
                rebuilt.push_str(part);
            }
            assert_eq!(rebuilt, body);
            assert_eq!(doc.chars, body.chars().count());
            doc.save(&path, "txt")?;
            assert_eq!(std::fs::read(&path)?, body.as_bytes());
            assert!(doc.save(&path, "json").is_err());
        }
        Ok(())
    }
}
