//! 添加节点弹窗。目录树、端口筛选和预览读取后端目录与本地蓝图索引。
//! 弹窗关闭便释放当前预览与搜索索引，取消、悬停、切换筛选不产生撤销记录。
use super::*;
use egui::{Rect, ScrollArea, UiBuilder, pos2};

pub(super) struct Preview {
    pub(super) class: String,
    doc: V,
    canvas: Canvas,
    geometry: Geometry,
    gallery: crate::gallery::Gallery,
}
impl Preview {
    pub(super) fn new(entry: &Entry, catalog: &V) -> Self {
        let mut node = entry.create(catalog, Pos2::ZERO);
        placement::fit_search_node(&mut node, &catalog[&entry.class]);
        // 不借用当前文档的 ID、图库、上传队列或选中状态，避免预览复用已有输出。
        node["id"] = json!(1);
        let doc = json!({"nodes":[node],"links":[]});
        let geometry = Geometry::new(&doc, catalog, &[]);
        let mut canvas = Canvas::default();
        canvas.fit = false;
        Self {
            class: entry.class.clone(),
            doc,
            geometry,
            canvas,
            gallery: Default::default(),
        }
    }

    /// 独立节点预览跟随原版锚点，指针指向正文左上角，标题位于其上方。
    /// 预览与实际节点共用 CPU 画布和控件排版，任何命中动作都不转交主文档。
    pub(super) fn overlay(
        &mut self,
        ui: &mut Ui,
        catalog: &V,
        viewport: Rect,
        at: Pos2,
        zoom: f32,
    ) {
        self.canvas.zoom = zoom;
        self.canvas.transparent = true;
        self.canvas.offset = at.to_vec2();
        ui.scope_builder(
            UiBuilder::new().id_salt("shelf-preview").max_rect(viewport),
            |inner| {
                inner.set_clip_rect(viewport.intersect(inner.clip_rect()));
                inner.visuals_mut().disabled_alpha = 1.;
                inner.disable();
                inner.set_opacity(0.75);
                let _ = self.canvas.show(
                    inner,
                    &self.doc,
                    &self.geometry,
                    (catalog, false),
                    &self.gallery,
                    ("", 0.),
                );
            },
        );
    }

    fn show(&mut self, ui: &mut Ui, entry: &Entry, catalog: &V) {
        ui.horizontal(|ui| {
            ui.strong("节点预览");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(&entry.info.source).color(BLUE)).truncate());
            });
        });
        let size = vec2(
            ui.available_width(),
            (ui.available_height() * 0.56).max(68.),
        );
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let bounds = self.geometry.rects[0];
        let zoom = ((size.x - 26.) / bounds.width())
            .min((size.y - 24.) / bounds.height())
            .clamp(0.005, 1.);
        self.canvas.zoom = zoom;
        self.canvas.offset = rect.center() - bounds.center() * zoom;
        ui.scope_builder(
            UiBuilder::new().id_salt("read-only-node").max_rect(rect),
            |inner| {
                inner.set_clip_rect(inner.clip_rect().intersect(rect));
                inner.visuals_mut().disabled_alpha = 1.;
                inner.disable();
                // 无可交互的画布响应，且不分派预览动作。拖线和节点编辑仍只由主画布处理。
                let _ = self.canvas.show(
                    inner,
                    &self.doc,
                    &self.geometry,
                    (catalog, false),
                    &self.gallery,
                    ("", 0.),
                );
            },
        );
        ui.add_space(4.);
        ScrollArea::vertical()
            .id_salt(("node-details", &entry.class))
            .show(ui, |ui| {
                ui.strong(&entry.name);
                ui.weak(&entry.info.category);
                if entry.port.is_some() {
                    ui.colored_label(BLUE, &entry.detail);
                }
                for (label, types) in [
                    ("输入", &entry.info.inputs),
                    ("输出", &entry.info.outputs),
                    ("别名", &entry.info.aliases),
                ] {
                    if !types.is_empty() {
                        ui.label(format!("{label}    {}", types.join(" · ")));
                    }
                }
                let desc = entry.description(catalog);
                if !desc.is_empty() {
                    ui.separator();
                    ui.label(desc);
                }
            });
    }
}

/// 分类列表展示当前路径和直属子级。按完整路径比较，image 不会误选 image_tools。
impl facets::Filters {
    fn categories(&mut self, ui: &mut Ui, count: usize) -> bool {
        let mut next = None;
        let title = if self.category.is_empty() {
            format!("全部分类   {count}")
        } else {
            "←  全部分类".to_owned()
        };
        if ui
            .selectable_label(self.category.is_empty(), title)
            .clicked()
        {
            next = Some(String::new());
        }
        ui.separator();
        ScrollArea::vertical()
            .id_salt(("category-tree", &self.category))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut path = String::new();
                for name in self.category.split('/').filter(|s| !s.is_empty()) {
                    if !path.is_empty() {
                        path.push('/');
                    }
                    path.push_str(name);
                    let current = path == self.category;
                    let name = facets::category_label(name);
                    let label = if current {
                        name.to_owned()
                    } else {
                        format!("←  {name}")
                    };
                    if ui
                        .add(Button::selectable(current, label).truncate())
                        .on_hover_text(&path)
                        .clicked()
                    {
                        next = Some(path.clone());
                    }
                }
                let prefix = if path.is_empty() {
                    String::new()
                } else {
                    format!("{path}/")
                };
                let mut children: Vec<_> = self
                    .tree
                    .iter()
                    .filter_map(|(name, count)| {
                        let child = name
                            .strip_prefix(&prefix)
                            .filter(|s| !s.is_empty() && !s.contains('/'))?;
                        Some((name, count, child))
                    })
                    .collect();
                // 常用根分类排在插件目录之前。按完整路径存储，不合并同名分支。
                children.sort_by_key(|(_, _, child)| {
                    [
                        "image",
                        "model",
                        "video",
                        "audio",
                        "text",
                        "utilities",
                        "advanced",
                        "3d",
                        "partner",
                    ]
                    .iter()
                    .position(|v| v == child)
                    .unwrap_or(usize::MAX)
                });
                for (name, count, child) in children {
                    let (rect, response) = ui
                        .allocate_exact_size(vec2(ui.available_width(), 25.), egui::Sense::click());
                    let p = ui.painter_at(rect);
                    if response.hovered() {
                        p.rect_filled(rect, 4, ui.visuals().widgets.hovered.bg_fill);
                    }
                    let center = rect.left_center() + vec2(8., 0.);
                    let text_clip = Rect::from_min_max(rect.min, rect.max - vec2(44., 0.));
                    p.with_clip_rect(p.clip_rect().intersect(text_clip)).text(
                        center,
                        egui::Align2::LEFT_CENTER,
                        facets::category_label(child),
                        egui::FontId::proportional(14.),
                        ui.visuals().text_color(),
                    );
                    p.text(
                        rect.right_center() - vec2(8., 0.),
                        egui::Align2::RIGHT_CENTER,
                        count.to_string(),
                        egui::FontId::proportional(13.),
                        C::from_rgb(154, 180, 212),
                    );
                    if response
                        .on_hover_text(name)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        next = Some(name.clone());
                    }
                }
            });
        if let Some(category) = next
            && category != self.category
        {
            self.category = category;
            return true;
        }
        false
    }

    fn bar(&mut self, ui: &mut Ui, wide: bool) -> bool {
        let mut changed = false;
        let w = ((ui.available_width() - 170.) / 3.).clamp(88., 170.);
        ui.horizontal_wrapped(|ui| {
            if !wide {
                ui.toggle_value(&mut self.browse, "分类");
            }
            for (i, label) in ["输入", "输出", "来源"].iter().enumerate() {
                let value = &mut self.values[i];
                let search = &mut self.filter_text[i];
                let all = format!("全部{label}");
                let selected = if value.is_empty() {
                    all.clone()
                } else {
                    format!("{label}  {value}")
                };
                egui::ComboBox::from_id_salt(("node-facet", i))
                    .width(w)
                    .height(288.)
                    .selected_text(selected)
                    .truncate()
                    .show_ui(ui, |ui| {
                        ui.set_min_width(184.);
                        ui.add(
                            egui::TextEdit::singleline(search)
                                .desired_width(182.)
                                .hint_text(format!("查找{label}")),
                        );
                        changed |= ui.selectable_value(value, String::new(), &all).clicked();
                        let needle = search.trim().to_lowercase();
                        for name in &self.options[i] {
                            if (needle.is_empty() || name.to_lowercase().contains(&needle))
                                && ui.selectable_label(*value == *name, name).clicked()
                            {
                                value.clone_from(name);
                                changed = true;
                            }
                        }
                        if changed {
                            search.clear();
                        }
                    });
            }
            changed |= ui
                .checkbox(&mut self.expanded, "扩展检索")
                .on_hover_text(
                    "同时匹配英文后端标题、插件、来源和分类，拖线时按端口分行并可搜索端口名。",
                )
                .changed();
            changed |= ui
                .checkbox(&mut self.include_hidden, "显示弃用和开发节点")
                .changed();
            if ui
                .add_enabled(self.active(), Button::new("清除筛选"))
                .clicked()
            {
                self.reset();
                changed = true;
            }
        });
        changed
    }
}

fn column(ui: &mut Ui, rect: Rect, id: &str) -> Ui {
    let mut inner = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    inner.set_clip_rect(rect.intersect(ui.clip_rect()));
    inner
}
impl Picker {
    pub(super) fn content(&mut self, ui: &mut Ui, nudge: isize, enter: bool, catalog: &V) -> bool {
        let width = ui.available_width();
        let wide = width >= 640.;
        let height = ui.ctx().content_rect().height();
        let details = preview_enabled(ui.ctx()) && width >= 880. && height >= 460.;
        if !details {
            // 关闭右侧预览或缩成单栏后即可释放隔离画布和它缓存的节点布局。
            self.preview = None;
        }
        let previous = (self.filters.include_hidden, self.filters.expanded);
        let mut changed = self.filters.bar(ui, wide);
        if previous != (self.filters.include_hidden, self.filters.expanded) {
            self.filters
                .index(self.entries.as_deref().unwrap_or_default());
        }
        let h = (height - 232.).clamp(84., 462.);
        let (body, _) = ui.allocate_exact_size(vec2(width, h), egui::Sense::hover());
        let mut center = body;
        if wide || self.filters.browse {
            let w = if wide {
                (width * 0.21).min(200.)
            } else {
                width
            };
            let rect = Rect::from_min_size(body.min, vec2(w, h));
            let mut inner = column(ui, rect, "categories");
            let picked = self.filters.categories(&mut inner, self.filters.count);
            if picked {
                self.filters.browse = false;
            }
            changed |= picked;
            center.min.x += w + 12.;
        }
        if changed {
            self.filter();
            self.focus = true;
        }
        if !wide && center.min.x > body.left() {
            return false;
        }
        if details {
            center.max.x -= 300.;
        }
        let mut results = column(ui, center, "results");
        let (choose, hovered) = self.rows(&mut results, nudge, enter, h - 28.);
        if details {
            // 键盘选中后不让静止指针在下一帧抢回预览。只有移动光标才改预览，
            // 结果区域外仍展示当前键盘选择。悬停本身不改变 Enter 的目标。
            if nudge != 0 || changed {
                self.keyboard = true;
            }
            if ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                self.keyboard = false;
            }
            let row = if self.keyboard {
                self.row
            } else {
                hovered.unwrap_or(self.row)
            };
            if let Some(e) = self
                .matches
                .get(row)
                .and_then(|i| self.entries.as_ref()?.get(*i))
            {
                let rect = Rect::from_min_max(pos2(center.right() + 12., body.top()), body.max);
                let mut inner = column(ui, rect, "preview");
                if self.preview.as_ref().is_none_or(|p| p.class != e.class) {
                    self.preview = Some(Preview::new(e, catalog));
                }
                if let Some(preview) = &mut self.preview {
                    preview.show(&mut inner, e, catalog);
                }
            } else {
                self.preview = None;
            }
        }
        choose
    }
}
