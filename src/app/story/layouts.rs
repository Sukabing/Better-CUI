//! 只画后端实际声明的版式。目录随编辑器冻结，后台刷新不能改变用户正要点选的格子。
//! 选择只修改草稿中的 ID，不拷贝目录、生成提示词或触发任务。
use super::*;
use egui::{Align2, FontId, Sense, Shape, Stroke};

#[derive(PartialEq)]
struct Page {
    id: String,
    name: String,
    english: String,
    width: u64,
    height: u64,
    panels: Vec<Vec<Pos2>>,
}

impl Page {
    /// 目录来自网络或离线 JSON。限制顶点总数并拒绝超出整页的坐标，
    /// 避免把损坏数据交给 CPU 光栅器，也不靠裁剪伪造一个可选的布局。
    fn parse(value: &V) -> Option<Self> {
        let id = value["id"].as_str()?;
        let name = value["name"].as_str()?;
        let english = text(&value["name_en"]);
        let width = value["width"].as_u64()?;
        let height = value["height"].as_u64()?;
        let polygons = value["panels"].as_array()?;
        if id.is_empty()
            || id.len() > 128
            || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || name.is_empty()
            || name.len() > 256
            || english.len() > 256
            || !(1..=16384).contains(&width)
            || !(1..=16384).contains(&height)
            || !(1..=32).contains(&polygons.len())
        {
            return None;
        }
        let mut panels = Vec::new();
        for polygon in polygons {
            let points = polygon.as_array()?;
            if !(3..=32).contains(&points.len()) {
                return None;
            }
            let mut ring = Vec::new();
            for point in points {
                let [x, y] = point.as_array()?.as_slice() else {
                    return None;
                };
                let (x, y) = (x.as_f64()?, y.as_f64()?);
                if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                    return None;
                }
                ring.push(Pos2::new(x as f32, y as f32));
            }
            panels.push(ring);
        }
        Some(Self {
            id: id.to_owned(),
            name: name.to_owned(),
            english: english.to_owned(),
            width,
            height,
            panels,
        })
    }

    fn matches(&self, id: &str) -> bool {
        !id.is_empty() && (id == self.id || id == self.name || id == self.english)
    }

    /// 目录的本地名称和英文名均可检索。另支持直接粘贴报告中的完整或部分 ID。
    /// 仅缩小候选范围，绝不能把模糊命中的第一项写回正文。
    fn contains(&self, query: &str) -> bool {
        query.is_empty()
            || [&self.id, &self.name, &self.english]
                .iter()
                .any(|label| label.to_lowercase().contains(query))
    }

    fn fits(&self, layout: &V) -> bool {
        match (layout.get("width"), layout.get("height")) {
            (None, None) => true,
            (Some(w), Some(h)) => w == self.width && h == self.height,
            _ => false,
        }
    }

    fn card(
        &self,
        ui: &mut Ui,
        index: usize,
        selected: usize,
        current: bool,
        enabled: bool,
    ) -> bool {
        let (rect, response) = ui.allocate_exact_size(
            vec2(70., 118.),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let accent = if enabled { BLUE } else { C::GRAY };
            let fill = if current {
                C::from_rgb(36, 79, 129)
            } else if response.hovered() && enabled {
                C::from_rgb(61, 69, 82)
            } else {
                C::from_rgb(28, 31, 38)
            };
            painter.rect_filled(rect, 5., fill);
            let aspect = self.width as f32 / self.height as f32;
            let size = vec2(62f32.min(90. * aspect), 90f32.min(62. / aspect));
            let page = egui::Rect::from_center_size(rect.center_top() + vec2(0., 49.), size);
            painter.rect_filled(
                page,
                1.,
                if enabled {
                    C::from_gray(234)
                } else {
                    C::from_gray(130)
                },
            );
            // 只描边，斜格和凹多边形也不要求三角剖分。编号取阅读顺序，不能按 x 排序。
            for (i, poly) in self.panels.iter().enumerate() {
                let points = poly
                    .iter()
                    .map(|p| page.min + vec2(p.x * size.x, p.y * size.y))
                    .collect::<Vec<_>>();
                let bounds = egui::Rect::from_points(&points);
                let stroke = if i == selected && enabled {
                    Stroke::new(1.6, C::from_rgb(20, 107, 204))
                } else {
                    Stroke::new(0.8, C::from_gray(48))
                };
                painter.add(Shape::closed_line(points, stroke));
                if bounds.width() >= 10. && bounds.height() >= 11. {
                    painter.text(
                        bounds.center(),
                        Align2::CENTER_CENTER,
                        i + 1,
                        FontId::proportional(9.),
                        stroke.color,
                    );
                }
            }
            painter.text(
                rect.center_bottom() - vec2(0., 12.),
                Align2::CENTER_CENTER,
                format!("版式 {:02}", index + 1),
                FontId::proportional(12.),
                if current { C::WHITE } else { accent },
            );
        }
        let warning = if enabled {
            ""
        } else {
            "\n正文尺寸不匹配，未修改尺寸"
        };
        response
            .on_hover_text(format!(
                "{}\n{}\n{} · {}×{}{}",
                self.name, self.english, self.id, self.width, self.height, warning
            ))
            .clicked()
    }
}

mod selection;
use selection::Seed;

#[derive(Default)]
pub(super) struct Palette {
    pages: Vec<Page>,
    previous: Option<usize>,
    overridden: bool,
    compatible: bool,
    seeded: bool,
    seed: Seed,
    invalid: bool,
    // 只随当前编辑器存活，不属于草稿、保存数据或后端的选版条件。
    query: String,
}

impl Palette {
    pub(super) fn read(catalog: &V, doc: &V, node: &V) -> Self {
        let options = &catalog["MossJSONPage"]["input"]["required"]["layout_override"][1];
        let values = list(&options["better_cui_layouts"]);
        // 漏掉一项就会改变种子取余和后续所有索引。不能用残缺目录预测。
        let invalid = || Self {
            invalid: true,
            ..Self::default()
        };
        if values.len() > 512 {
            return invalid();
        }
        let Some(pages) = values.iter().map(Page::parse).collect::<Option<Vec<_>>>() else {
            return invalid();
        };
        let mut ids = HashSet::new();
        if pages.iter().any(|page| !ids.insert(&page.id)) {
            return invalid();
        }
        let previous = Self::report(&pages, doc, node);
        let (overridden, seed) = Seed::read(node);
        Self {
            pages,
            previous,
            query: String::new(),
            overridden,
            seed,
            invalid: false,
            // 旧兼容包只接受固定目录 ID。仅凭有缩略图不能推断支持新语法。
            compatible: catalog["MossJSONPage"]["category"] == "Better-CUI/compat",
            seeded: options["better_cui_seeded_layout"] == true,
        }
    }

    /// 仅更新本兼容包认识且此前与格数一致的模式。固定 ID、未知扩展和
    /// 原本就有冲突的记录由用户核对，不能靠相似的字符串推测其含义。
    pub(super) fn resize_mode(&self, layout: &mut V, old: usize, new: usize) {
        if old == new || self.overridden || !self.compatible {
            return;
        }
        for prefix in ["auto:", "page_", "seeded:"] {
            if (prefix != "seeded:" || self.seeded)
                && layout["layout_id"] == format!("{prefix}{old}")
            {
                layout["layout_id"] = json!(format!("{prefix}{new}"));
                return;
            }
        }
    }

    /// 仅识别本节点报告输出直连的唯一 ShowText。旧报告可能已过期，只提供显式选择，
    /// 名称和画幅需同时命中目录，绝不把角色、场景或其它缓存文本写入节点。
    fn report(pages: &[Page], doc: &V, node: &V) -> Option<usize> {
        let dst = report::sink(doc, node)?;
        let line = crate::extensions::single_display(dst)?.lines().next()?;
        let (name, size) = line.split_once("版面=")?.1.split_once('｜')?;
        let mut hits = pages.iter().enumerate().filter(|(_, page)| {
            page.matches(name.trim()) && format!("{}×{}", page.width, page.height) == size.trim()
        });
        let (index, _) = hits.next()?;
        hits.next().is_none().then_some(index)
    }

    /// 含手工框的执行副本需要明确的目录 ID。种子与自动模式仍存在多种可能。
    fn fixed_page(&self, layout: &V, count: usize) -> Option<&Page> {
        self.pages.iter().find(|page| {
            !self.overridden
                && page.id == text(&layout["layout_id"])
                && page.panels.len() == count
                && page.fits(layout)
        })
    }

    pub(super) fn fixed(&self, layout: &V, count: usize) -> bool {
        self.fixed_page(layout, count).is_some()
    }

    /// 用户看到的是编辑器打开时的缩略图。后台目录刷新可能复用 ID 而改变尺寸、
    /// 轮廓或格序，创建前需确认同一张版式仍在；无关版式的增删不妨碍创建。
    pub(super) fn unchanged(&self, now: &Self, layout: &V, count: usize) -> bool {
        self.fixed_page(layout, count)
            .is_some_and(|page| now.fixed_page(layout, count) == Some(page))
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        layout: &mut V,
        count: usize,
        selected: usize,
        seed: &str,
    ) {
        if self.invalid {
            ui.colored_label(C::LIGHT_YELLOW, "版式目录损坏或超限，无法预览。");
            return;
        }
        if self.pages.is_empty() {
            return;
        }
        if self
            .pages
            .iter()
            .any(|p| p.matches(text(&layout["layout_id"])) && p.panels.len() != count)
        {
            ui.colored_label(C::LIGHT_YELLOW, "固定版式与当前格数不符，请重新选版。");
        }
        let choices: Vec<_> = self
            .pages
            .iter()
            .filter(|p| p.panels.len() == count)
            .collect();
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("{} 格 · {} 种版式", count, choices.len()));
            if ui.button("按格数生成文字").clicked() {
                layout["layout_id"] = json!(format!("auto:{count}"));
            }
            if self.seeded {
                // 外接输入可能在排队时才确定种子。草稿仅记录模式，让后端用最终值选版。
                let token = format!("seeded:{count}");
                let available = choices.iter().filter(|p| p.fits(layout)).count();
                let button =
                    egui::Button::new("按种子选版").selected(text(&layout["layout_id"]) == token);
                if ui
                    .add_enabled(available > 0, button)
                    .on_hover_text(format!(
                        "按最终种子在 {available} 个匹配格数和尺寸的版式中选择，以运行报告为准。"
                    ))
                    .clicked()
                {
                    layout["layout_id"] = json!(token);
                }
            }
            if let Some(page) = self.straight(layout, count)
                && ui
                    .button("采用直格 01")
                    .on_hover_text(format!(
                        "固定为 {} · {}×{}。来自历史样本的直格选项，不能推断原插件规则。",
                        page.id, page.width, page.height
                    ))
                    .clicked()
            {
                layout["layout_id"] = json!(page.id);
            }
        });
        if self.overridden {
            ui.colored_label(
                C::LIGHT_YELLOW,
                "版式受外层覆盖、接线或记录冲突影响，仅显示正文。",
            );
        }
        if let Some(page) = self.previous.map(|i| &self.pages[i])
            && page.panels.len() == count
            && page.fits(layout)
            && ui
                .button("采用上次报告版式")
                .on_hover_text(format!(
                    "{} · {}×{}\n历史报告可能已过期，请核对后应用",
                    page.name, page.width, page.height
                ))
                .clicked()
        {
            layout["layout_id"] = json!(page.id);
        }
        let predicted = self.preview(ui, layout, count, seed);
        if choices.is_empty() {
            return;
        }
        let current = choices.iter().copied().find(|p| match predicted {
            Some(page) => page.id == p.id,
            None => p.matches(text(&layout["layout_id"])),
        });
        let mut reset = false;
        ui.horizontal_wrapped(|ui| {
            reset = ui
                .add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("搜索版式名或 ID")
                        .desired_width(146.)
                        .char_limit(256),
                )
                .changed();
            if ui
                .add_enabled(!self.query.is_empty(), Button::new("清空搜索"))
                .clicked()
            {
                self.query.clear();
                reset = true;
            }
            if let Some(page) = current
                && ui
                    .button("定位当前")
                    .on_hover_text("仅按当前版式 ID 筛选，不修改草稿")
                    .clicked()
            {
                self.query.clone_from(&page.id);
                reset = true;
            }
        });
        let query = self.query.trim().to_lowercase();
        let hits: Vec<_> = choices
            .iter()
            .enumerate()
            .filter(|(_, p)| p.contains(&query))
            .collect();
        if !query.is_empty() {
            ui.weak(format!("匹配 {} / {} 种版式", hits.len(), choices.len()));
        }
        // 从列表尾部开始检索时也要立即看到首项。保留原目录编号，避免筛选后误选。
        let mut strip = egui::ScrollArea::horizontal().id_salt(("layouts", count));
        if reset {
            strip = strip.horizontal_scroll_offset(0.);
        }
        if !hits.is_empty() {
            strip.show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, page) in hits {
                        if page.card(
                            ui,
                            i,
                            selected,
                            current.is_some_and(|p| p.id == page.id),
                            page.fits(layout),
                        ) {
                            layout["layout_id"] = json!(page.id);
                        }
                    }
                });
            });
        }
        if let Some(page) = current {
            ui.label(format!("{} × {} · {}", page.width, page.height, page.name));
        }
    }
}

#[test]
fn layout_rejects_invalid_points_and_stale_reports() {
    let meta = json!({"id":"safe","name":"单格","width":128,"height":64,
        "panels":[[[0.,0.],[1.,0.],[1.,1.],[0.,1.]]]});
    let page = Page::parse(&meta).unwrap();
    assert!(!page.fits(&json!({"width":64,"height":128})));
    let mut invalid = meta.clone();
    invalid["panels"][0][1][1] = json!(1.2);
    assert!(Page::parse(&invalid).is_none());
    let mut doc = json!({"links":[[1,1,6,2,0,"STRING"]],"nodes":[{
        "id":2,"type":"ShowText|pysssss","inputs":[{"link":1}],
        "widgets_values":["版面=单格 ｜ 64×128"]}]});
    let node = json!({"id":1});
    let pages = [page];
    assert_eq!(Palette::report(&pages, &doc, &node), None);
    doc["nodes"][0]["widgets_values"][0] = json!("版面=单格 ｜ 128×64");
    doc["nodes"][0]["widgets_values_named"] = json!({"text_0":"旧记录"});
    assert_eq!(Palette::report(&pages, &doc, &node), None);
    let report = "版面=单格 ｜ 128×64";
    doc["nodes"][0]["widgets_values_named"] = json!({"text_0":[report]});
    doc["nodes"][0]["widgets_values"] = json!([[report]]);
    assert_eq!(Palette::report(&pages, &doc, &node), Some(0));
    for values in [
        json!([[report, report]]),
        json!([report, report]),
        json!([[[report]]]),
    ] {
        doc["nodes"][0]["widgets_values"] = values;
        assert_eq!(Palette::report(&pages, &doc, &node), None);
    }
    doc["nodes"][0]["widgets_values"] = json!([[report]]);
    doc["nodes"][0]["widgets_values_named"] = V::Null;
    doc["links"][0][2] = json!(0);
    assert_eq!(Palette::report(&pages, &doc, &node), None);
}

/// 只在内存副本上点选本地三格样本的历史版面，不向后端发送样本或打印其正文。
#[test]
#[ignore = "需要本地版式目录与含已知三格报告的副本"]
fn storyboard_catalog_layouts() -> Result<()> {
    let path = std::env::var("BETTER_CUI_STORY_WORKFLOW")?;
    let doc = load(std::path::Path::new(&path))?;
    let mut app = App::new(doc.clone(), None, String::new());
    app.catalog =
        serde_json::from_slice(&std::fs::read(std::env::var("BETTER_CUI_STORY_CATALOG")?)?)?;
    let idx = list(&doc["nodes"]).iter().position(local).unwrap();
    app.inspect_node(&doc["nodes"][idx]["id"].to_string())?;
    app.open_story()?;
    let editor = app.story.as_ref().unwrap();
    ensure!(!editor.dirty() && editor.palette.pages.len() == 196);
    let page = &editor.palette.pages[editor.palette.previous.unwrap()];
    ensure!(page.id == "catalog_3_straight_01");
    let mut expected = editor.data.clone();
    expected["layout"]["layout_id"] = json!(page.id);
    let ctx = egui::Context::default();
    for label in ["整页版式", "采用上次报告版式", "应用到节点"] {
        super::tests::click(&ctx, &mut app, label, 950.);
    }
    ensure!(app.story.is_none() && app.undo.len() == 1);
    ensure!(Editor::new(&app, idx)?.data == expected);
    app.history(false);
    ensure!(app.doc == doc);
    println!("story_palette pages=196 panels=3 previous=matched apply=ok undo=ok");
    Ok(())
}

/// 只读历史目录。分别计数直接读取单条展示文本和命中目录版式的次数。
/// 上次报告不保证与本轮正文相符。测试不应用版面，也不打印任何用户数据。
#[test]
#[ignore = "需要 PNG 历史目录与含授权版式的离线节点目录"]
fn historical_show_text() -> Result<()> {
    history(false)
}

/// 可单独选择含分镜的子目录。这里不要求图库，但每个分镜都必须能进入编辑器，
/// 核对报告版式后原样应用不能改动正文或生成撤销记录。
#[test]
#[ignore = "需要独立的分镜 PNG 子目录与含授权版式的离线节点目录"]
fn historical_story_pages() -> Result<()> {
    history(true)
}

#[cfg(test)]
fn history(story_only: bool) -> Result<()> {
    let mut dirs = vec![std::path::PathBuf::from(
        std::env::var_os("BETTER_CUI_PNG_HISTORY").context("缺少 PNG 目录")?,
    )];
    let catalog = crate::compat::read_catalog(std::path::Path::new(
        &std::env::var_os("BETTER_CUI_STORY_CATALOG").context("缺少版式目录")?,
    ))?;
    let (mut files, mut reports, mut matched, mut unique, mut gallery, mut prompts) =
        (0, 0, 0, 0, 0, 0);
    let mut names = std::collections::BTreeSet::new();
    let (mut reviews, mut direct_pages, mut direct_texts) = (0, 0, 0);
    let (mut editable, mut omitted, mut omitted_editable) = (0, 0, 0);
    let mut audit = [0usize; 9];
    let (mut straight, mut same) = (0, 0);
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let ty = entry.file_type()?;
            if ty.is_dir() {
                dirs.push(entry.path());
            } else if ty.is_file()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
            {
                files += 1;
                let Ok(doc) = crate::graph::load(&entry.path()) else {
                    continue;
                };
                // 在内存副本中模拟逐个选择「采用画布文字」。分别报告无需选择的
                // 命中数和选择后的总数，不能把显式解决冲突计为自动恢复。
                let mut reviewed = doc.clone();
                for n in reviewed["nodes"].as_array_mut().unwrap() {
                    if let Some(new) = crate::app::show_cache::resolved(n, true) {
                        ensure!(crate::extensions::single_display(n).is_none());
                        ensure!(crate::extensions::single_display(&new).is_some());
                        reviews += 1;
                        *n = new;
                    }
                }
                for (idx, node) in list(&doc["nodes"]).iter().enumerate() {
                    if node["type"] == crate::multiline::JSON_PAGE {
                        reports += 1;
                        // 先看未经选择的原件，避免用后面明确选择过的副本掩盖冲突。
                        if let Ok(data) =
                            serde_json::from_str::<V>(text(&node["widgets_values"][0]))
                            && let Some(review) = super::report::Review::read(&doc, node, &data)
                        {
                            for (total, n) in audit.iter_mut().zip(review.counts()) {
                                *total += n;
                            }
                        }
                        direct_pages +=
                            usize::from(Palette::read(&catalog, &doc, node).previous.is_some());
                        let palette = Palette::read(&catalog, &reviewed, node);
                        ensure!(!palette.pages.is_empty(), "离线目录没有版式");
                        if let Some(index) = palette.previous {
                            matched += 1;
                            let page = &palette.pages[index];
                            names.insert(page.id.clone());
                            // 只验证能否像用户一样点选，不把旧记录当成版式算法的答案。
                            if let Ok(data) =
                                serde_json::from_str::<V>(text(&node["widgets_values"][0]))
                                && list(&data["panels"]).len() == page.panels.len()
                                && page.fits(&data["layout"])
                                && !palette.overridden
                            {
                                unique += 1;
                                // 目录能匹配旧报告并不代表正文能进入编辑器。实际打开内存副本，
                                // 单列没有 composition 的页面，确保打开后没有偷偷补写字段。
                                let missing = list(&data["panels"])
                                    .iter()
                                    .any(|p| p.get("composition").is_none());
                                omitted += usize::from(missing);
                                let mut app = App::new(reviewed.clone(), None, String::new());
                                app.catalog =
                                    json!({"MossJSONPage":catalog[crate::multiline::JSON_PAGE]});
                                if let Ok(editor) = Editor::new(&app, idx) {
                                    ensure!(
                                        !editor.dirty() && editor.palette.previous == Some(index),
                                        "分镜编辑器改变了草稿或上次版式"
                                    );
                                    // 仅在内存中点选直格并核对撤销。历史报告是否相同单独计数，
                                    // 不能倒过来用报告筛选待选的直格或判定自动算法。
                                    if story_only
                                        && let Some(fixed) = editor
                                            .palette
                                            .straight(&data["layout"], editor.order.len())
                                    {
                                        let before = app.doc.clone();
                                        let mut draft = Editor::new(&app, idx)?;
                                        draft.data["layout"]["layout_id"] = json!(fixed.id);
                                        draft.apply(&mut app)?;
                                        ensure!(
                                            Editor::new(&app, idx)?.data["layout"]["layout_id"]
                                                == fixed.id
                                        );
                                        if app.doc != before {
                                            app.history(false);
                                        }
                                        ensure!(app.doc == before && app.undo.is_empty());
                                        straight += 1;
                                        same += usize::from(page.id == fixed.id);
                                    }
                                    if story_only {
                                        let before = app.doc.clone();
                                        editor.apply(&mut app)?;
                                        ensure!(
                                            app.doc == before && app.undo.is_empty(),
                                            "分镜原样应用未能保留原始文档"
                                        );
                                    }
                                    editable += 1;
                                    omitted_editable += usize::from(missing);
                                }
                            }
                        }
                    } else if node["type"] == crate::board::CLASS {
                        gallery += 1;
                        for link in list(&doc["links"])
                            .iter()
                            .filter(|l| slot(l, 1) == &node["id"] && slot(l, 2) == 1)
                        {
                            let found = |graph: &V| {
                                list(&graph["nodes"]).iter().any(|dst| {
                                    &dst["id"] == slot(link, 3)
                                        && &dst["inputs"][0]["link"] == slot(link, 0)
                                        && crate::extensions::single_display(dst).is_some()
                                })
                            };
                            if found(&reviewed) {
                                direct_texts += usize::from(found(&doc));
                                prompts += 1;
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    println!(
        "png_display files={files} reviews={reviews} direct_pages={direct_pages} direct_texts={direct_texts} story={reports} matched={matched} applicable={unique} distinct={} galleries={gallery} nonempty={prompts}",
        names.len()
    );
    println!(
        "png_story editor={editable} omitted={omitted} omitted_editor={omitted_editable} submitted=0 written=0"
    );
    if story_only {
        println!("png_straight applied={straight} matches_report={same} written=0");
    }
    let [
        compared,
        conflicts,
        different,
        ambiguous,
        missing,
        prompt,
        rows,
        name,
        style,
    ] = audit;
    println!("png_pair prompt={prompt} rows={rows} name={name} style={style}");
    println!(
        "png_report matched={compared} conflicts={conflicts} differing={different} ambiguous={ambiguous} missing={missing}"
    );
    if story_only {
        ensure!(
            reports > 0
                && reports == matched
                && matched == unique
                && unique == editable
                && omitted == omitted_editable,
            "存在未能恢复的分镜报告、版式或编辑器"
        );
    } else {
        ensure!(matched > 0 && unique > 0 && prompts > 0, "未覆盖分镜与图库");
    }
    Ok(())
}
