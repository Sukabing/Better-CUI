//! 常驻节点库与双击搜索共用目录、端口筛选、模糊排序和默认控件。
//! 悬浮节点只存在于独立预览图中，确认前不会分配真实 ID、产生历史或提交任务。
use super::*;
mod folders;
mod stars;
use egui::{Context, Rect, ScrollArea, Sense};

#[derive(Default)]
pub(in crate::app) struct Shelf {
    pub(in crate::app) open: bool,
    picker: Picker,
    pub(super) blueprints: blueprints::Library,
    favorites: BTreeSet<String>,
    only_favorites: bool,
    stars: stars::Stars,
    // 仅在目录、路径或搜索改变时重建，滚动时只绘制当前视口的行。
    rows: Vec<Row>,
    placement: Option<Placement>,
    // 诊断回放使用实际布局后的命中位置，不依赖字体、分辨率或分类顺序。
    pub(in crate::app) example_hit: Option<Pos2>,
    example_star: Option<Pos2>,
    pub(in crate::app) demo_blueprint: bool,
}

enum Row {
    Category(String, usize),
    Node(usize),
    Saved(usize, String),
}

struct Placement {
    entry: usize,
    preview: panel::Preview,
    // 从侧栏拖入时在第一次松手提交。点选后必须等画布上另一次按下和松开，
    // 否则选择条目自身的释放事件会在侧栏边缘创建节点。
    armed: bool,
}

impl Shelf {
    /// 诊断只读取已经绘制的星号及相应状态，点击仍然从原生输入路径进入。
    pub(in crate::app) fn example_star(&self) -> Result<(Pos2, bool)> {
        Ok((
            self.example_star.context("回放目标星标未显示")?,
            self.favorites.contains(self.probe_class()),
        ))
    }

    fn probe_class(&self) -> &'static str {
        if self.demo_blueprint {
            "SubgraphBlueprint.渐变合成"
        } else {
            "EmptyImage"
        }
    }

    pub(super) fn blueprint_demo(&mut self) {
        self.view_blueprints();
        self.picker.filters.category = format!("{}/User", blueprints::CATEGORY);
        self.demo_blueprint = true;
    }

    pub(super) fn exit_blueprints(&mut self) {
        self.picker.filters.category.clear();
        self.search_for("");
    }
    pub(super) fn view_blueprints(&mut self) {
        self.only_favorites = false;
        self.stars.clear_editor();
        self.picker.filters.category = blueprints::CATEGORY.into();
        self.search_for("");
    }

    pub(in crate::app) fn search_for(&mut self, query: &str) {
        self.picker.query = query.to_owned();
        self.refresh();
    }

    pub(in crate::app) fn cancel(&mut self) -> bool {
        self.placement.take().is_some()
    }

    pub(in crate::app) fn hide(&mut self) {
        self.open = false;
        self.stars.clear_editor();
        self.refresh();
    }

    pub(in crate::app) fn refresh(&mut self) {
        // 目录更新可能重排或移除同一索引处的类型。绝不在旧放置中使用新声明。
        self.cancel();
        self.rows = Vec::new();
        let query = std::mem::take(&mut self.picker.query);
        let filters = facets::Filters {
            category: std::mem::take(&mut self.picker.filters.category),
            include_hidden: self.picker.filters.include_hidden,
            ..Default::default()
        };
        self.picker = Picker {
            query,
            filters,
            ..Default::default()
        };
    }

    pub(in crate::app) fn weights_arrived(&mut self, weights: &backend::SearchWeights) {
        self.picker.weights_arrived(weights);
    }

    /// 空查询逐层浏览。输入后搜索当前分类及其后代，收藏视图只按类型名识别，
    /// 不把同名翻译、各插件的同名末级目录或同一节点的端口混在一起。
    fn rebuild(&mut self) {
        self.cancel();
        self.rows.clear();
        let p = &mut self.picker;
        p.filter();
        if self.only_favorites {
            self.saved_rows();
            return;
        }
        let folder = &p.filters.category;
        let browsing = p.query.trim().is_empty();
        if browsing {
            for (path, count) in &p.filters.tree {
                let parent = path.rsplit_once('/').map_or("", |x| x.0);
                if parent == folder {
                    self.rows.push(Row::Category(path.clone(), *count));
                }
            }
        }
        let entries = p.entries.as_deref().unwrap_or_default();
        for &id in &p.matches {
            let e = &entries[id];
            if !browsing || e.info.category == *folder {
                self.rows.push(Row::Node(id));
            }
        }
    }

    fn show(&mut self, ui: &mut Ui, catalog: &V, weights: &backend::SearchWeights) {
        if self.picker.entries.is_none() {
            self.picker.index_all(catalog, weights, &self.blueprints);
            self.rebuild();
        }
        let mut changed = false;
        ui.horizontal(|ui| {
            changed |= ui
                .selectable_value(&mut self.only_favorites, false, "全部节点")
                .changed();
            changed |= ui
                .selectable_value(&mut self.only_favorites, true, "已收藏")
                .on_hover_text(self.stars.hint())
                .changed();
        });
        if changed {
            self.stars.clear_editor();
            self.picker.filters.category.clear();
        }
        changed |= self.star_controls(ui);
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.picker.query)
                .id_salt("library-query")
                .desired_width(f32::INFINITY)
                .hint_text("搜索节点、别名、i:IMAGE …"),
        );
        changed |= search.changed();
        if search.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
            search.surrender_focus();
        }
        ui.horizontal(|ui| {
            if !self.picker.query.is_empty() && ui.small_button("清空搜索").clicked() {
                self.picker.query.clear();
                changed = true;
            }
            if ui
                .checkbox(&mut self.picker.filters.include_hidden, "含旧版和开发节点")
                .changed()
            {
                self.picker
                    .filters
                    .index(self.picker.entries.as_deref().unwrap_or_default());
                changed = true;
            }
        });
        if !self.picker.filters.category.is_empty() {
            let path = self.picker.filters.category.clone();
            ui.horizontal(|ui| {
                if ui.button("← 上级").clicked() {
                    self.picker.filters.category =
                        path.rsplit_once('/').map_or("", |v| v.0).to_owned();
                    changed = true;
                }
                if ui.button("根目录").clicked() {
                    self.picker.filters.category.clear();
                    changed = true;
                }
                ui.add(
                    egui::Label::new(facets::category_label(
                        path.rsplit('/').next().unwrap_or(""),
                    ))
                    .truncate(),
                )
                .on_hover_text(path);
            });
        }
        if changed {
            self.rebuild();
        }
        ui.separator();
        ui.weak(if self.placement.is_some() {
            "点击画布放置 · Esc 取消"
        } else {
            "单击后放置，或直接拖入画布"
        });
        if catalog.is_null() {
            ui.weak("未加载目录 · 可使用本地节点");
        }
        self.example_hit = None;
        self.example_star = None;
        if self.rows.is_empty() {
            ui.weak(if self.only_favorites {
                "当前范围内没有收藏"
            } else {
                "没有匹配项，试试返回根目录或减少筛选条件"
            });
            return;
        }
        let mut scroll = ScrollArea::vertical()
            .id_salt("library-results")
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.picker.scroll) {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        let entries = self.picker.entries.as_deref().unwrap_or_default();
        let probe_class = self.probe_class();
        let mut next = None;
        let mut mark = None;
        let mut edit = None;
        scroll.show_rows(ui, 44., self.rows.len(), |ui, range| {
            for row in range {
                let (label, detail, id) = match &self.rows[row] {
                    Row::Category(path, n) => {
                        let leaf = path
                            .trim_end_matches('/')
                            .rsplit('/')
                            .next()
                            .unwrap_or_default();
                        if self.only_favorites {
                            (
                                format!("›   {leaf}"),
                                format!("收藏文件夹   ·   {n} 项"),
                                None,
                            )
                        } else {
                            (
                                format!("›   {}", facets::category_label(leaf)),
                                format!("{leaf}   ·   {n} 项"),
                                None,
                            )
                        }
                    }
                    Row::Saved(i, path) => (entries[*i].name.clone(), path.clone(), Some(*i)),
                    Row::Node(i) if entries[*i].blueprint.is_some() => {
                        let e = &entries[*i];
                        (e.name.clone(), e.detail.clone(), Some(*i))
                    }
                    Row::Node(i) => {
                        let e = &entries[*i];
                        (
                            e.name.clone(),
                            if e.name == e.class {
                                e.detail.clone()
                            } else {
                                e.class.clone()
                            },
                            Some(*i),
                        )
                    }
                };
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::hover());
                let mut area = rect;
                if let Some(i) = id {
                    let e = &entries[i];
                    area.max.x -= 32.;
                    let star = Rect::from_min_max(egui::pos2(area.right(), rect.top()), rect.max);
                    let saved = match &self.rows[row] {
                        Row::Saved(_, path) => Some(path.as_str()),
                        _ => None,
                    };
                    if let Some(next) =
                        stars::star(ui, star, e, saved, &self.favorites, self.stars.enabled())
                    {
                        mark = Some(next);
                    }
                    if e.class == probe_class && ui.clip_rect().contains(area.center()) {
                        self.example_hit = Some(area.center());
                        self.example_star = Some(star.center());
                    }
                }
                let folder = match &self.rows[row] {
                    Row::Category(path, _) if self.only_favorites => Some(path),
                    _ => None,
                };
                let mut mode = None;
                if let Some(path) = folder {
                    area.max.x -= 32.;
                    if self.stars.enabled() {
                        let r = Rect::from_min_max(egui::pos2(area.right(), rect.top()), rect.max);
                        let btn = ui
                            .put(r, Button::new("…").frame(false))
                            .on_hover_text("文件夹操作");
                        egui::Popup::menu(&btn)
                            .id(ui.make_persistent_id(("folder-menu", path)))
                            .show(|ui| folders::menu(ui, &mut mode));
                    }
                }
                let res = ui.interact(
                    area,
                    ui.scope_id().with(("library-item", row, folder)),
                    if id.is_some() {
                        Sense::click_and_drag()
                    } else {
                        Sense::click()
                    },
                );
                let p = ui.painter_at(area);
                if id.is_some_and(|i| self.placement.as_ref().is_some_and(|v| v.entry == i)) {
                    p.rect_filled(area, 5, C::from_rgb(36, 57, 85));
                } else if res.hovered() {
                    p.rect_filled(area, 5, ui.visuals().widgets.hovered.bg_fill);
                }
                let left = if let Some(path) = folder {
                    if self.stars.enabled() {
                        res.context_menu(|ui| folders::menu(ui, &mut mode));
                        if let Some(action) = mode {
                            edit = Some((path.clone(), action));
                        }
                    }
                    folders::draw(&p, area.min + vec2(16., 22.), &self.stars.snapshot, path);
                    32.
                } else {
                    8.
                };
                p.text(
                    area.min + vec2(left, 3.),
                    egui::Align2::LEFT_TOP,
                    &label,
                    egui::FontId::proportional(15.),
                    ui.visuals().text_color(),
                );
                p.text(
                    area.min + vec2(left, 24.),
                    egui::Align2::LEFT_TOP,
                    detail,
                    egui::FontId::proportional(12.),
                    C::from_rgb(153, 195, 220),
                );
                if res.clicked() || res.drag_started_by(egui::PointerButton::Primary) {
                    next = Some((row, res.drag_started()));
                }
                if let Some(i) = id {
                    let e = &entries[i];
                    res.on_hover_ui(|ui| {
                        ui.set_max_width(320.);
                        ui.strong(&e.name);
                        ui.weak(format!("{} · {}", e.class, e.info.source));
                        ui.label(&e.detail);
                        let desc = e.description(catalog);
                        if !desc.is_empty() {
                            ui.label(desc);
                        }
                    });
                }
            }
        });
        if let Some((path, mode)) = edit {
            self.cancel();
            self.stars.edit_folder(&path, mode);
        } else if let Some(paths) = mark {
            self.change_stars(paths);
        } else if let Some((row, armed)) = next {
            match &self.rows[row] {
                Row::Category(path, _) => {
                    if self.only_favorites {
                        self.stars.clear_editor();
                        self.stars.folder = path.clone();
                    } else {
                        self.picker.filters.category = path.clone();
                    }
                    self.rebuild();
                }
                Row::Saved(i, _) | Row::Node(i) => {
                    search.surrender_focus();
                    self.placement = Some(Placement {
                        entry: *i,
                        preview: panel::Preview::new(&entries[*i], catalog),
                        armed,
                    });
                }
            }
            ui.ctx().request_repaint();
        }
    }
}

impl App {
    pub(in crate::app) fn toggle_nodes(&mut self) {
        if self.node_library.open {
            self.node_library.hide();
            return;
        }
        self.library.hide();
        self.models.cancel_drag();
        self.models.open = false;
        self.node_library.open = true;
        if self.catalog.is_null()
            && !self.busy
            && self.reconnect.is_none()
            && crate::valid_server(&self.base)
        {
            self.start(false);
        }
    }

    pub(in crate::app) fn toggle_models(&mut self) {
        if self.models.open {
            self.models.cancel_drag();
            self.models.open = false;
        } else if !self.block_offline() {
            let (kind, loader) = self
                .canvas
                .selected
                .last()
                .and_then(|&i| models::target(&self.g()["nodes"][i]))
                .unwrap_or((self.models.kind, self.models.loader));
            self.focus_models(kind, loader);
        }
    }

    pub(in crate::app) fn node_library_panel(&mut self, ui: &mut Ui) {
        if !self.node_library.open {
            return;
        }
        // 从“保存到工作流库”等其他入口也可能打开左栏，避免同时占用两份宽度。
        if self.models.open || self.library.open {
            self.node_library.hide();
            return;
        }
        // 工具栏可能在这一帧 drain_events 之后才打开侧栏。
        self.poll_node_stars(ui.ctx());
        Panel::left("node-library")
            .default_size(302.)
            .min_size(236.)
            .show(ui, |ui| {
                self.blueprint_controls(ui);
                self.node_library
                    .show(ui, &self.catalog, &self.search_weights);
            });
        if !self.node_library.open {
            self.node_library.hide();
        }
    }

    /// 释放时才从同一份目录创建默认控件。放在中央画布之后处理，使点击时
    /// 使用当帧的相机和裁剪范围，也不会让新节点接收到创建它的释放事件。
    pub(in crate::app) fn place_from_library(&mut self, ui: &mut Ui, viewport: Rect) {
        let Some(placement) = &mut self.node_library.placement else {
            return;
        };
        let (pressed, released, down, pos) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_released(),
                i.pointer.primary_down(),
                i.pointer.interact_pos(),
            )
        });
        let pos = pos.filter(|p| viewport.contains(*p) && !self.minimap.covers(viewport, *p));
        if pressed && pos.is_some() {
            placement.armed = true;
        }
        if placement.armed && !down {
            let id = placement.entry;
            self.node_library.cancel();
            if released
                && let Some(at) = pos
                && let Some(e) = self
                    .node_library
                    .picker
                    .entries
                    .as_ref()
                    .and_then(|v| v.get(id))
                    .cloned()
                && let Err(e) = self.insert_entry(&e, self.canvas.world(at), None)
            {
                self.status = e.to_string();
            }
            ui.ctx().request_repaint();
        } else if let Some(at) = pos {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            placement
                .preview
                .overlay(ui, &self.catalog, viewport, at, self.canvas.zoom);
        }
    }

    pub(in crate::app) fn placing_node(&self) -> bool {
        self.node_library.placement.is_some()
    }

    pub(in crate::app) fn cancel_placement(&mut self, ctx: &Context) {
        if !self.placing_node() {
            return;
        }
        // 对齐原版 LGraphCanvas 的悬浮放置。放置期间删除键的目标是临时节点，
        // 必须在通用快捷键之前消费按下事件，避免误删原有选区或同时退出子图。
        let cancelled = ctx.input_mut(|i| {
            let before = i.events.len();
            i.events.retain(|event| {
                !matches!(
                    event,
                    egui::Event::Key {
                        key: Key::Escape | Key::Delete | Key::Backspace,
                        pressed: true,
                        ..
                    }
                )
            });
            before != i.events.len()
        });
        if cancelled
            || !self.canvas_clipboard(ctx)
            || egui::Popup::is_any_open(ctx)
            || ctx.input(|i| !i.focused || i.pointer.secondary_pressed())
        {
            self.node_library.cancel();
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
#[path = "shelf_tests.rs"]
pub(super) mod tests;
