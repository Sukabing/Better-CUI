//! 空白添加、正反向接线、Shift 分支共用一个搜索器。弹窗只保存选择意图，
//! 确认时在副本上完成建节点、替换旧线和分线点修复，成功后只记一次历史。
use super::*;
use crate::canvas::{Geometry, LinkStart};
use std::sync::Arc;
mod blueprints;
mod facets;
mod placement;
pub(super) use placement::{Placement, follow, preview_enabled, set_follow, set_preview};
mod panel;
mod release;
mod search;
pub(super) mod shelf;
#[cfg(test)]
mod tests;

struct Source {
    start: LinkStart,
    kinds: Vec<String>,
    // 从输入往回拖时，候选必须提供输出；子图边界的内外方向相反。
    want_output: bool,
    parameter: bool,
}

impl Source {
    fn new(g: &V, start: LinkStart) -> Result<Self> {
        let want_output = start.want_output();
        let mut kinds = Vec::new();
        for endpoint in start.fixed(g)? {
            let p = endpoint_port(g, endpoint, !want_output);
            ensure!(p.is_object(), "起始端口不存在");
            let kind = text(&p["type"]).to_owned();
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        Ok(Self {
            start,
            kinds,
            want_output,
            parameter: matches!(start,LinkStart::Input((Some(i),j)) if {
                let p=&g["nodes"][i]["inputs"][j];
                p["widget"]["name"].is_string() && matches!(text(&p["type"]),"INT"|"FLOAT"|"BOOLEAN"|"COMBO"|"STRING")
            }),
        })
    }
}

impl Entry {
    /// 预览和确认都从相同的默认控件与端口构造，预览本身没有持久 ID。
    fn create(&self, catalog: &V, pos: Pos2) -> V {
        if let Some(bp) = &self.blueprint {
            let mut node = bp.fragment["nodes"][0].clone();
            node["pos"] = json!([pos.x, pos.y]);
            node
        } else if crate::notes::TYPES.contains(&self.class.as_str()) {
            crate::notes::create(&self.class, pos.into())
        } else {
            prompt::create(&self.class, &catalog[&self.class], pos.into())
        }
    }
}

#[derive(Clone)]
struct Entry {
    blueprint: Option<Arc<blueprints::Blueprint>>,
    class: String,
    name: String,
    detail: String,
    keywords: String,
    frequency: f64,
    // 静态资源登记位置独立于频率，空查询与输入文字时分别使用两者。
    top_index: Option<usize>,
    // 目标槽位在确认前已经筛好。初始位置由搜索起点和节点宽度决定。
    port: Option<usize>,
    wildcard: bool,
    info: Arc<facets::Info>,
}

#[derive(Default)]
pub(super) struct Picker {
    // 节点库与弹窗复用索引，但分类浏览需要完整列表，不受弹窗结果上限约束。
    modal: bool,
    at: Pos2,
    source: Option<Source>,
    release: Option<release::Release>,
    query: String,
    entries: Option<Vec<Entry>>,
    matches: Vec<usize>,
    row: usize,
    focus: bool,
    scroll: bool,
    composing: bool,
    keyboard: bool,
    filters: facets::Filters,
    preview: Option<panel::Preview>,
}

impl Picker {
    pub(super) fn refresh(&mut self) {
        // 异步收到新 object_info 后保留已输入的文本，丢弃旧端口序号。
        self.entries = None;
        self.preview = None;
        if let Some(release) = &mut self.release {
            release.invalidate();
        }
    }
    /// 延迟到达时只更新下一次查询的权重，不移动眼前的行和键盘选区。
    pub(super) fn weights_arrived(&mut self, weights: &backend::SearchWeights) {
        for entry in self.entries.iter_mut().flatten() {
            entry.frequency = weights.get(&entry.class).copied().unwrap_or_default();
            entry.top_index = weights.get_index_of(&entry.class);
        }
    }
    #[cfg(test)]
    fn index(&mut self, catalog: &V, weights: &backend::SearchWeights) {
        self.index_all(catalog, weights, &Default::default());
    }
    fn index_all(
        &mut self,
        catalog: &V,
        weights: &backend::SearchWeights,
        library: &blueprints::Library,
    ) {
        let mut entries = vec![];
        let mut add = |class: &str, meta: &V, category: &str| {
            let blueprint = library
                .items
                .get(class)
                .filter(|_| !catalog[class].is_object())
                .cloned();
            let name = class_title(class, meta);
            let mut info = facets::Info::new(meta, category, class);
            info.names = search::Names::new(class, name, &info.aliases);
            let frequency = weights.get(class).copied().unwrap_or_default();
            let top_index = weights.get_index_of(class);
            let info = Arc::new(info);
            let localized = category
                .split('/')
                .map(facets::category_label)
                .collect::<Vec<_>>()
                .join("/");
            let keywords = format!(
                "{class} {name} {category} {localized} {} {} {} {}",
                text(&meta["display_name"]),
                info.source,
                info.aliases.join(" "),
                text(&meta["python_module"])
            );
            let Some(src) = &self.source else {
                entries.push(Entry {
                    blueprint,
                    class: class.into(),
                    name: name.into(),
                    detail: localized,
                    frequency,
                    top_index,
                    keywords: keywords.to_lowercase(),
                    port: None,
                    wildcard: false,
                    info,
                });
                return;
            };
            // 单靠 required/optional 推断会错过动态输入，还会列出上传按钮等隐藏槽。
            // 每次打开只构造一次默认形态，滚动与打字时不重复解析节点目录。
            let out = src.want_output;
            let node = if let Some(bp) = &blueprint {
                bp.fragment["nodes"][0].clone()
            } else {
                prompt::create(class, meta, [0., 0.])
            };
            let mut g = json!({});
            g["nodes"] = V::Array(vec![node]);
            let mut layout = None;
            for (i, p) in list(&g["nodes"][0][if out { "outputs" } else { "inputs" }])
                .iter()
                .enumerate()
            {
                let ty = text(&p["type"]);
                if !src.kinds.iter().all(|kind| compatible(kind, ty)) {
                    continue;
                }
                let geometry = layout.get_or_insert_with(|| Geometry::new(&g, catalog, &[]));
                if geometry.socket_position(0, out, i).is_none() {
                    continue;
                }
                let detail = format!(
                    "{} {}   ·   {}    {}",
                    if out { "输出" } else { "输入" },
                    i + 1,
                    text(&p["name"]),
                    ty
                );
                entries.push(Entry {
                    blueprint: blueprint.clone(),
                    class: class.into(),
                    name: name.into(),
                    keywords: format!("{keywords} {detail}").to_lowercase(),
                    detail,
                    frequency,
                    top_index,
                    port: Some(i),
                    wildcard: matches!(ty, "" | "*" | "0"),
                    info: info.clone(),
                });
            }
        };
        if self.source.is_none() {
            for class in crate::notes::TYPES {
                add(class, &V::Null, "本地便签 笔记 注释 utilities");
            }
        }
        // 独立参数的输出在接线后才有类型。只对普通控件的反向拖线提供它，
        // 避免通配符让 IMAGE/MODEL 等不接受标量的输入也显示该节点。
        if !catalog[crate::primitive::CLASS].is_object()
            && self.source.as_ref().is_none_or(|s| s.parameter)
        {
            add(
                crate::primitive::CLASS,
                &json!({"display_name":"Primitive · 共用参数"}),
                "utilities/primitive 共用参数 常量",
            );
        }
        // Reroute 是原版前端内置的虚拟节点，后端目录通常不含它。
        // 通配端口仍参与普通的正反向拖线搜索与按端口定位。
        if !catalog[legacy::CLASS].is_object() {
            add(
                legacy::CLASS,
                &V::Null,
                "本地 旧版 中继 分线 转接 utilities",
            );
        }
        for (class, m) in catalog.as_object().into_iter().flatten() {
            add(class, m, text(&m["category"]));
        }
        for (class, bp) in &library.items {
            if !catalog[class].is_object() {
                add(class, &bp.meta, text(&bp.meta["category"]));
            }
        }
        self.filters.index(&entries);
        self.entries = Some(entries);
        self.filter();
    }
    #[cfg(test)]
    fn choose(&self, app: &mut App) -> Result<()> {
        self.accept(app, &egui::Context::default())
    }

    #[cfg(test)]
    pub(super) fn expand_ports(&mut self) {
        self.filters.expanded = true;
        self.filter();
    }

    /// 单行输入框处理 Enter 时会交出焦点。先取走列表命令，即使没有匹配项
    /// 也能继续打字。组词和上屏帧的方向键、回车与 Esc 只作用于输入法。
    fn navigation(&mut self, ctx: &egui::Context) -> (isize, bool) {
        use egui::{Event, ImeEvent};
        // 输入类型弹层有自己的文本框和 Esc，不能同时确认下方的节点。
        if egui::Popup::is_any_open(ctx) {
            return (0, false);
        }
        ctx.input_mut(|input| {
            let mut ime = self.composing;
            for event in &input.events {
                match event {
                    Event::Ime(ImeEvent::Preedit { text, .. }) => self.composing = !text.is_empty(),
                    Event::Ime(ImeEvent::Commit(_)) => self.composing = false,
                    _ => continue,
                }
                ime = true;
            }
            let (mut delta, mut enter) = (0, false);
            input.events.retain(|event| {
                let Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                match key {
                    Key::ArrowUp if !ime => delta -= 1,
                    Key::ArrowDown if !ime => delta += 1,
                    Key::Enter if !ime && !modifiers.command => enter = true,
                    Key::Enter => {}
                    Key::Escape if ime => {}
                    _ => return true,
                }
                false
            });
            (delta, enter)
        })
    }

    fn rows(
        &mut self,
        ui: &mut Ui,
        nudge: isize,
        enter: bool,
        viewport: f32,
    ) -> (bool, Option<usize>) {
        let mut hovered = None;
        let count = self.matches.len();
        if count > 0 && nudge != 0 {
            self.row = (self.row as isize + nudge).rem_euclid(count as isize) as usize;
            self.scroll = true;
        }
        ui.weak(format!(
            "{count} 个匹配     ↑ ↓ 选择     Enter 添加     Esc 取消"
        ));
        let mut choose = count > 0 && enter;
        let height = 44.;
        if count == 0 {
            ui.add_space(20.);
            ui.centered_and_justified(|ui| ui.weak("没有匹配的节点，试试减少筛选条件"));
            return (false, None);
        }
        let mut scroll = egui::ScrollArea::vertical()
            .max_height(viewport)
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.scroll) {
            scroll = scroll.vertical_scroll_offset(
                (self.row as f32 * (height + ui.spacing().item_spacing.y)
                    - (viewport - height) * 0.5)
                    .max(0.),
            );
        }
        let entries = self.entries.as_deref().unwrap_or_default();
        scroll.show_rows(ui, height, count, |ui, range| {
            for i in range {
                let e = &entries[self.matches[i]];
                let (rect, response) = ui
                    .allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::click());
                let painter = ui.painter_at(rect);
                let fill = if i == self.row {
                    C::from_rgb(36, 57, 85)
                } else if response.hovered() {
                    ui.visuals().widgets.hovered.bg_fill
                } else {
                    ui.visuals().faint_bg_color
                };
                painter.rect_filled(rect, 5, fill);
                let label = if e.name == e.class {
                    e.name.clone()
                } else {
                    format!("{}    ·    {}", e.name, e.class)
                };
                painter.text(
                    rect.min + vec2(10., 4.),
                    egui::Align2::LEFT_TOP,
                    &label,
                    egui::FontId::proportional(15.),
                    ui.visuals().text_color(),
                );
                painter.text(
                    rect.min + vec2(10., 24.),
                    egui::Align2::LEFT_TOP,
                    &e.detail,
                    egui::FontId::proportional(13.),
                    C::from_rgb(153, 195, 220),
                );
                if response.hovered() {
                    hovered = Some(i);
                }
                if response
                    .on_hover_text(format!("{label}\n{}\n{}", e.detail, e.info.source))
                    .clicked()
                {
                    self.row = i;
                    choose = true;
                }
            }
        });
        (choose, hovered)
    }
}

impl App {
    pub(super) fn open_picker(&mut self, at: Pos2, start: Option<LinkStart>) -> Result<()> {
        let source = start.map(|s| Source::new(self.g(), s)).transpose()?;
        // 结束画布内编辑，避免上一处文本框收到搜索框的 Ctrl+Enter。
        self.widget = None;
        self.search = Some(Picker {
            modal: true,
            at,
            source,
            release: None,
            entries: None,
            matches: vec![],
            row: 0,
            query: String::new(),
            focus: true,
            scroll: true,
            composing: false,
            keyboard: false,
            filters: facets::Filters::default(),
            preview: None,
        });
        if self.catalog.is_null() {
            self.start(false);
        }
        Ok(())
    }

    /// 先在文档副本上展开蓝图。拖线时接入端口和新增全部子图只占一次历史。
    fn insert_entry(
        &mut self,
        e: &Entry,
        pos: Pos2,
        connection: Option<(LinkStart, usize)>,
    ) -> Result<()> {
        self.place_entry(e, pos, connection, true)
    }

    /// 跟随光标时选中新节点，关闭跟随或从松线菜单添加时保留选区。蓝图也走同一条接线路径，
    /// 避免从分类面板添加蓝图时遗漏换线规则，或产生多余的子图历史。
    fn place_entry(
        &mut self,
        e: &Entry,
        pos: Pos2,
        connection: Option<(LinkStart, usize)>,
        select_new: bool,
    ) -> Result<()> {
        let (g, idx, expanded) = if let Some(bp) = &e.blueprint {
            let (doc, idx) = crate::clipboard::place_blueprint(
                &self.doc,
                self.sub,
                &bp.fragment,
                pos.into(),
                &self.catalog,
            )?;
            (graph(&doc, self.sub).clone(), idx, Some(doc))
        } else {
            let mut g = self.g().clone();
            let idx = insert(&mut g, e.create(&self.catalog, pos))?;
            (g, idx, None)
        };
        // 通过统一移线入口换号，确保搜索和菜单都迁移已有分线点与样式。
        self.finish_insertion(g, idx, connection, expanded, select_new)?;
        if let Some(bp) = &e.blueprint {
            self.status = format!("已放置蓝图 · {}", e.name);
            if bp.warning {
                self.status
                    .push_str(" · 边界连线类型不匹配，请进入子图核对后再执行");
            }
            if let Some(reason) = &bp.legacy {
                self.status
                    .push_str(&format!(" · 保留旧代理控件（{reason}）"));
            }
        }
        Ok(())
    }

    pub(super) fn insert_from_search(
        &mut self,
        node: V,
        connection: Option<(LinkStart, usize)>,
    ) -> Result<()> {
        let mut g = self.g().clone();
        let idx = insert(&mut g, node)?;
        self.finish_insertion(g, idx, connection, None, true)
    }

    /// 原版按目录中的对端类型决定是否有默认项。中键不会展开搜索、
    /// 切换选区或丢弃正在编辑的属性，但连线与撤销仍走完整的插入事务。
    pub(super) fn insert_middle(&mut self, endpoint: Endpoint, out: bool, pos: Pos2) -> Result<()> {
        let slot = endpoint_port(self.g(), endpoint, out);
        if !middle_defaults::supported(&self.catalog, slot, out) {
            return Ok(());
        }
        let start = if out {
            LinkStart::Output(endpoint)
        } else {
            LinkStart::Input(endpoint)
        };
        let mut g = self.g().clone();
        let idx = insert(&mut g, legacy::create(pos.into()))?;
        self.finish_insertion(g, idx, Some((start, 0)), None, false)
    }

    fn finish_insertion(
        &mut self,
        mut g: V,
        idx: usize,
        connection: Option<(LinkStart, usize)>,
        expanded: Option<V>,
        select_new: bool,
    ) -> Result<()> {
        if let Some((start, i)) = connection {
            let end = (Some(idx), i);
            match start {
                LinkStart::Input(to) => crate::primitive::attach(&mut g, end, to, &self.catalog)?,
                LinkStart::Output(from) => {
                    crate::primitive::attach(&mut g, from, end, &self.catalog)?
                }
                _ => {
                    start.apply(&mut g, end)?;
                }
            }
        }
        legacy::after_links(&mut g, self.g());
        crate::primitive::after_links(&mut g, self.g());
        crate::autogrow::after_links(&mut g, self.g(), &self.catalog);
        self.checkpoint();
        if let Some(doc) = expanded {
            self.doc = doc;
        }
        *self.edit() = g;
        crate::switches::after_edit(&mut self.doc, self.sub);
        if select_new {
            self.canvas.cancel_drag();
            self.canvas.selected = vec![idx];
            self.widget = None;
        }
        Ok(())
    }

    pub(super) fn search_window(&mut self, ctx: &egui::Context) {
        let Some(mut picker) = self.search.take() else {
            return;
        };
        if picker.release.as_ref().is_some_and(|r| r.menu) {
            match picker.menu(self, ctx) {
                Ok(true) => self.search = Some(picker),
                Ok(false) => ctx.request_repaint(),
                Err(e) => self.status = e.to_string(),
            }
            return;
        }
        let mut cancel = false;
        let mut park = None;
        let (nudge, enter) = picker.navigation(ctx);
        let dialog = egui::Modal::new(egui::Id::unique("node-picker")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(220., 1040.));
            ui.horizontal(|ui| {
                ui.heading("添加节点");
                if let Some(s) = &picker.source {
                    ui.colored_label(
                        BLUE,
                        format!(
                            "{}  {}",
                            if s.want_output {
                                "上游输出"
                            } else {
                                "下游输入"
                            },
                            s.kinds.join(" + ")
                        ),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    cancel = ui.button("取消").clicked();
                    if let Some(s) = &picker.source
                        && s.start.can_park(self.g())
                        && ui
                            .button("保留线头")
                            .on_hover_text(if crate::canvas::release::park_enabled(ctx) {
                                "也可先拉出线，再按住 Ctrl 在空白处松手"
                            } else {
                                "保留可续接的线头。可在画面设置中启用 Ctrl 留线"
                            })
                            .clicked()
                    {
                        park = Some(s.start);
                    }
                });
            });
            let input = ui.add(
                egui::TextEdit::singleline(&mut picker.query)
                    .desired_width(f32::INFINITY)
                    .hint_text("搜索节点、别名、分类或端口名称"),
            );
            if picker.focus {
                input.request_focus();
                picker.focus = false;
            }
            if self.catalog.is_null() {
                ui.label(&self.status);
                if !self.busy && ui.button("重试连接").clicked() {
                    self.start(false);
                }
            }
            if picker.entries.is_none() {
                picker.index_all(
                    &self.catalog,
                    &self.search_weights,
                    &self.node_library.blueprints,
                );
            } else if input.changed() {
                picker.keyboard = true;
                picker.filter();
            }
            picker.content(ui, nudge, enter, &self.catalog)
        });
        if cancel || dialog.should_close() {
            if let Err(e) = picker.cancel_release(self) {
                self.status = e.to_string();
            }
            ctx.request_repaint();
        } else if let Some(start) = park {
            let valid = picker
                .release
                .as_ref()
                .map_or(Ok(()), |r| r.validate(self.g(), start));
            if let Err(e) = valid.and_then(|()| self.action(Action::Park(start, picker.at))) {
                self.status = e.to_string();
            }
            ctx.request_repaint();
        } else if dialog.inner {
            // 键盘选择沿用搜索触发点。鼠标选行时原版以松开主键时的位置开始跟随，
            // 这里须先做屏幕到世界坐标的转换，避免下一次移动时在两处之间跳跃。
            if !enter
                && follow(ctx)
                && let Some(pointer) = ctx.input(|i| i.pointer.interact_pos())
            {
                picker.at = self.canvas.world(pointer);
            }
            if let Err(e) = picker.accept(self, ctx) {
                self.status = e.to_string();
            }
            ctx.request_repaint();
        } else {
            self.search = Some(picker);
        }
    }

    /// 计量时保留真实弹窗并滚动虚拟列表。零候选或没有滚动都不能计为通过。
    pub(crate) fn open_picker_probe(&mut self, catalog: V) -> Result<()> {
        self.completion = Default::default();
        self.catalog = catalog;
        self.picker_probe = true;
        self.open_picker(
            egui::pos2(405., 120.),
            Some(LinkStart::Output((Some(0), 0))),
        )
    }
    pub(crate) fn filter_picker_probe(&mut self) {
        if let Some(p) = &mut self.search {
            p.filters.category = "image".into();
            p.filters.values[1] = "IMAGE".into();
            p.keyboard = true;
        }
    }
    pub(super) fn scroll_picker(&mut self, s: f32) {
        if let Some(p) = &mut self.search {
            let last = p.matches.len().saturating_sub(1);
            p.row = (last as f32 * (0.5 + 0.45 * (s * 1.7).sin())) as usize;
            p.scroll = true;
        }
    }
    pub(super) fn verify_picker(&self) -> Result<()> {
        let p = self.search.as_ref().context("搜索已提前关闭")?;
        ensure!(
            p.matches.len() > 10 && p.row > 0 && self.doc == self.saved,
            "搜索列表未滚动或文档已变更"
        );
        println!(
            "picker_entries={} row={} unmodified=true",
            p.matches.len(),
            p.row
        );
        Ok(())
    }
}
