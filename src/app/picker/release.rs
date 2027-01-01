//! 端口在空白处松开后的临时菜单。弹窗内只保存连接意图，旧线在选择、
//! 点外部或取消搜索时才按原版规则处理，菜单和搜索切换不消耗撤销点。
use super::*;
use crate::canvas::release::{Behavior, Wire};
use egui::{Context, Order, ScrollArea};

/// 记录松手当帧的端点及移动中的边。异步刷新或切换工作流后不允许
/// 用旧下标断开后来连到同一个输入的另一条边。
pub(super) struct Release {
    origin: Pos2,
    count: usize,
    pub(super) menu: bool,
    cancelled: bool,
    original: V,
    pub(super) moved: Vec<V>,
    list: Option<List>,
    category: Option<String>,
}

struct List {
    title: String,
    suggestions: Vec<(String, Option<usize>)>,
    groups: BTreeMap<String, Vec<usize>>,
}

enum Choice {
    Keep,
    Outside,
    Escape,
    Park,
    Search,
    Add(usize),
}

fn moving(g: &V, start: LinkStart) -> Vec<V> {
    match start {
        LinkStart::MoveInput(e) => vec![input_link(g, e).clone()],
        LinkStart::MoveOutput(e) => output_links(g, e).to_vec(),
        _ => vec![],
    }
}

fn anchor(g: &V, start: LinkStart) -> Result<&V> {
    let fixed = start.fixed(g)?;
    let port = *fixed.first().context("找不到松线端口")?;
    let slot = endpoint_port(g, port, !start.want_output());
    ensure!(slot.is_object(), "松线端口已失效");
    Ok(slot)
}

impl Release {
    pub(super) fn invalidate(&mut self) {
        self.list = None;
    }
    pub(super) fn validate(&self, g: &V, start: LinkStart) -> Result<()> {
        ensure!(
            moving(g, start) == self.moved && anchor(g, start)? == &self.original,
            "松线期间端口已变化，请重新拖线"
        );
        Ok(())
    }

    fn build(&self, catalog: &V, source: &Source, entries: &[Entry]) -> List {
        let slot = &self.original;
        let ty = text(&slot["type"]);
        let name = text(&slot["name"]);
        let title = if name.is_empty() {
            ty.to_owned()
        } else {
            format!("{name} | {ty}")
        };
        let suggestions =
            middle_defaults::suggestions(catalog, slot, !source.want_output, self.count);
        let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut first = BTreeMap::new();
        for (index, e) in entries.iter().enumerate() {
            // 同一类有多个兼容输入时，菜单只列一次。要选具体端口可进入搜索。
            let first_index = *first.entry(e.class.as_str()).or_insert(index);
            if !e.info.hidden && first_index == index {
                let category = if e.info.category.is_empty() {
                    "其他"
                } else {
                    &e.info.category
                };
                groups.entry(category.to_string()).or_default().push(index);
            }
        }
        // 每次目录更新只解析一次名称。没有兼容槽位的建议保留顺序但禁用。
        let suggestions = suggestions
            .into_iter()
            .map(|class| {
                let index = first.get(class.as_str()).copied();
                (class, index)
            })
            .collect();
        List {
            title,
            suggestions,
            groups,
        }
    }
}

impl App {
    pub(in crate::app) fn release_link(
        &mut self,
        wire: Wire,
        behavior: Behavior,
        count: usize,
    ) -> Result<()> {
        let Wire { start, origin, at } = wire;
        let moved = moving(self.g(), start);
        if behavior == Behavior::None {
            if !moved.is_empty() {
                self.action(Action::DropMoved(moved))?;
            }
            return Ok(());
        }
        let original = anchor(self.g(), start)?.clone();
        self.open_picker(at, Some(start))?;
        self.search.as_mut().unwrap().release = Some(Release {
            origin,
            count,
            menu: behavior == Behavior::Menu,
            cancelled: false,
            original,
            moved,
            list: None,
            category: None,
        });
        Ok(())
    }

    /// 菜单插入以释放点作为节点原点，搜索则把选中的插槽对准释放点。
    /// 原版从已接输入移至新节点时替换旧边并生成新边号，不能先改动真实图。
    fn add_from_menu(&mut self, entry: &Entry, at: Pos2, start: LinkStart) -> Result<()> {
        let slot = entry.port.context("未找到可连接的端口")?;
        self.place_entry(entry, at, Some((start, slot)), false)
    }

    /// 把移动线转为悬空线也只能占一次撤销。先从副本断开原输入，避免
    /// 建立悬空边失败时丢掉旧线，或误断同端口的其它分支。
    fn park_menu(&mut self, start: LinkStart, at: Pos2) -> Result<()> {
        if !matches!(start, LinkStart::MoveInput(_) | LinkStart::MoveOutput(_)) {
            return self.action(Action::Park(start, at));
        }
        let mut doc = self.doc.clone();
        let g = graph_mut(&mut doc, self.sub);
        // 1.58.5 对整组换源只挂起第一个下游输入，随后删除组里所有旧边。
        // 必须先快照端点和边号，再开始拆线。单次撤销仍会还原全部支路。
        let first = start.fixed(g)?[0];
        let parked = if start.want_output() {
            LinkStart::Input(first)
        } else {
            LinkStart::Output(first)
        };
        for id in moving(g, start) {
            disconnect(g, &id);
        }
        let (mut next, point) = crate::routes::floating::park(&doc, self.sub, parked, at)?;
        legacy::after_links(&mut next, self.g());
        crate::primitive::after_links(&mut next, self.g());
        crate::autogrow::after_links(&mut next, self.g(), &self.catalog);
        self.checkpoint();
        *self.edit() = next;
        crate::switches::after_edit(&mut self.doc, self.sub);
        self.canvas.cancel_drag();
        self.canvas.points.insert(point);
        Ok(())
    }
}

impl Picker {
    pub(in crate::app) fn pending_link(&self) -> Option<Wire> {
        let r = self.release.as_ref()?;
        (!r.cancelled).then_some(Wire {
            start: self.source.as_ref()?.start,
            origin: r.origin,
            at: self.at,
        })
    }

    pub(super) fn cancel_release(&self, app: &mut App) -> Result<()> {
        if let Some(state) = &self.release
            && !state.cancelled
            && !state.moved.is_empty()
        {
            state.validate(app.g(), self.source.as_ref().unwrap().start)?;
            app.action(Action::DropMoved(state.moved.clone()))?;
        }
        Ok(())
    }

    /// 返回 true 表示继续保留此弹窗，包括从菜单切到搜索的那一帧。
    pub(super) fn menu(&mut self, app: &mut App, ctx: &Context) -> Result<bool> {
        if self.entries.is_none() {
            self.index_all(
                &app.catalog,
                &app.search_weights,
                &app.node_library.blueprints,
            );
        }
        let entries = self.entries.as_deref().unwrap();
        let source = self.source.as_ref().unwrap();
        let start = source.start;
        let state = self.release.as_mut().unwrap();
        if state.list.is_none() {
            state.list = Some(state.build(&app.catalog, source, entries));
        }
        let list = state.list.as_ref().unwrap();
        let at = self.at * app.canvas.zoom + app.canvas.offset;
        let id = egui::Id::unique("wire-context");
        let area = egui::Area::new(id)
            .order(Order::Foreground)
            .fixed_pos(at)
            .movable(false)
            .constrain(true)
            .sense(egui::Sense::hover());
        let mut choice = Choice::Keep;
        let window = egui::Modal::new(id)
            .area(area)
            .backdrop_color(C::TRANSPARENT)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(231.);
                        ui.strong(&list.title);
                        ui.separator();
                        ui.add_enabled_ui(!state.cancelled, |ui| {
                            let categories = state.category.is_some();
                            if ui.selectable_label(categories, "添加节点").clicked() {
                                state.category = (!categories).then(String::new);
                            }
                            let park = start.can_park(app.g())
                                || (matches!(
                                    start,
                                    LinkStart::MoveInput(_) | LinkStart::MoveOutput(_)
                                ) && start
                                    .fixed(app.g())
                                    .is_ok_and(|ends| ends.first().is_some_and(|e| e.0.is_some())));
                            if ui
                                .add_enabled(park, egui::Button::selectable(false, "添加分线点"))
                                .clicked()
                            {
                                choice = Choice::Park;
                            }
                            ui.separator();
                            if ui.selectable_label(false, "搜索").clicked() {
                                choice = Choice::Search;
                            }
                            if !list.suggestions.is_empty() {
                                ui.separator();
                                ScrollArea::vertical()
                                    .id_salt("suggestions")
                                    .max_height((ctx.content_rect().height() - 175.).max(60.))
                                    .show(ui, |ui| {
                                        for (class, index) in &list.suggestions {
                                            if ui
                                                .add_enabled(
                                                    index.is_some(),
                                                    egui::Button::selectable(false, class),
                                                )
                                                .clicked()
                                                && let Some(i) = *index
                                            {
                                                choice = Choice::Add(i);
                                            }
                                        }
                                    });
                            }
                        });
                    });
                    if let Some(category) = &mut state.category {
                        ui.separator();
                        ui.vertical(|ui| {
                            ui.set_width(247.);
                            ui.strong("按分类添加");
                            ui.separator();
                            ScrollArea::vertical()
                                .id_salt(("classes", &*category))
                                .max_height((ctx.content_rect().height() - 105.).clamp(54., 390.))
                                .show(ui, |ui| {
                                    if let Some(indices) = list.groups.get(category) {
                                        if ui.selectable_label(false, "‹ 返回分类").clicked()
                                        {
                                            category.clear();
                                        }
                                        for &i in indices {
                                            let entry = &entries[i];
                                            if ui
                                                .selectable_label(false, &entry.name)
                                                .on_hover_text(&entry.class)
                                                .clicked()
                                            {
                                                choice = Choice::Add(i);
                                            }
                                        }
                                    } else {
                                        for name in list.groups.keys() {
                                            let title = name
                                                .split('/')
                                                .map(facets::category_label)
                                                .collect::<Vec<_>>()
                                                .join(" / ");
                                            if ui.selectable_label(false, title).clicked() {
                                                category.clone_from(name);
                                            }
                                        }
                                    }
                                });
                        });
                    }
                });
            });
        if window.backdrop_response.clicked() {
            choice = Choice::Outside;
        } else if ctx.input(|i| i.key_pressed(Key::Escape)) {
            choice = Choice::Escape;
        }
        match choice {
            Choice::Keep => return Ok(true),
            Choice::Escape => {
                // 画布先取消连线，菜单留到外部点击。之后不能再次操作旧端点。
                state.cancelled = true;
                state.category = None;
                ctx.request_repaint();
                return Ok(true);
            }
            Choice::Outside => self.cancel_release(app)?,
            Choice::Search => {
                state.menu = false;
                state.list = None;
                self.focus = true;
                ctx.request_repaint();
                return Ok(true);
            }
            Choice::Park => {
                state.validate(app.g(), start)?;
                app.park_menu(start, self.at)?;
            }
            Choice::Add(index) => {
                state.validate(app.g(), start)?;
                app.add_from_menu(&entries[index], self.at, start)?;
            }
        }
        Ok(false)
    }
}
