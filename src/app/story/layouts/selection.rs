//! 兼容包的目录选择。预览使用当前草稿数字和打开时的目录，
//! 不请求后端、不改种子，只有明确固定时才把结果写入版式字段。
use super::*;

const MAX_SEED: u64 = (1 << 53) - 1;

#[derive(Default)]
pub(super) enum Seed {
    #[default]
    Draft,
    Outer(u64),
    Unknown(&'static str),
}

impl Seed {
    /// 实时连线和互相矛盾的副本都不提供可靠的执行值。仅种子未知时仍可手选固定版面。
    pub(super) fn read(node: &V) -> (bool, Self) {
        let values = &node["widgets_values"];
        let wired = |key: &str| {
            list(&node["inputs"])
                .iter()
                .any(|port| port["name"] == key && !port["link"].is_null())
        };
        let conflict = |key: &str, i: usize| {
            node.get("widgets_values_named")
                .is_some_and(|copy| copy.get(key) != Some(&values[i]))
        };
        let overridden = wired("layout_override")
            || conflict("layout_override", 1)
            || conflict("json_text", 0)
            || !text(&values[1]).trim().is_empty();
        let seed = if wired("seed_override") {
            Self::Unknown("种子已接线，运行时才确定版式。")
        } else if conflict("seed_override", 2) {
            Self::Unknown("外层种子的两份记录不一致，请先核对。")
        } else if values[2] == -1 {
            Self::Draft
        } else if let Some(n) = values[2].as_u64().filter(|n| *n <= MAX_SEED) {
            Self::Outer(n)
        } else {
            Self::Unknown("外层种子超出兼容包的范围。")
        };
        (overridden, seed)
    }

    fn value(&self, draft: &str) -> Result<u64, &'static str> {
        match self {
            Self::Draft => serde_json::from_str::<u64>(draft.trim())
                .ok()
                .filter(|n| *n <= MAX_SEED)
                .ok_or("预览需要 0 至 9007199254740991 的整数种子。"),
            Self::Outer(n) => Ok(*n),
            Self::Unknown(why) => Err(*why),
        }
    }
}

impl Palette {
    /// 历史样本只覆盖这三种格数。固定精确 ID，不依据筛选顺序替换缺失版面。
    pub(super) fn straight(&self, layout: &V, count: usize) -> Option<&Page> {
        if self.overridden || !matches!(count, 2 | 3 | 5) {
            return None;
        }
        let id = format!("catalog_{count}_straight_01");
        self.pages
            .iter()
            .find(|page| page.id == id && page.panels.len() == count && page.fits(layout))
    }

    /// 与 story.py 的 _geometry 一致。ID 限定为 ASCII，过滤和排序独立于检索框。
    /// 在 u64 中取余，以免在较窄的平台上截断大种子。
    fn pick(
        &self,
        layout: &V,
        count: usize,
        draft: &str,
    ) -> Result<(&Page, usize, usize), &'static str> {
        if self.overridden || !self.seeded || self.invalid {
            return Err("无法确认当前目录或外层覆盖。");
        }
        let seed = self.seed.value(draft)?;
        let mut pages: Vec<_> = self
            .pages
            .iter()
            .filter(|p| p.panels.len() == count && p.fits(layout))
            .collect();
        if pages.is_empty() {
            return Err("没有符合格数和尺寸的版式。");
        }
        pages.sort_unstable_by_key(|p| &p.id);
        let index = (seed % pages.len() as u64) as usize;
        Ok((pages[index], index + 1, pages.len()))
    }

    pub(super) fn preview(
        &self,
        ui: &mut Ui,
        layout: &mut V,
        count: usize,
        seed: &str,
    ) -> Option<&Page> {
        let id = text(&layout["layout_id"]);
        if !self.seeded || self.overridden || !id.starts_with("seeded:") {
            return None;
        }
        if id != format!("seeded:{count}") {
            ui.colored_label(C::LIGHT_YELLOW, "选版格数已变化，请重新按种子选版。");
            return None;
        }
        match self.pick(layout, count, seed) {
            Ok((page, rank, total)) => {
                let source = if matches!(self.seed, Seed::Outer(_)) {
                    "外层种子"
                } else {
                    "正文种子"
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{source}预览 · 第 {rank}/{total} 项"));
                    if ui
                        .button("固定预览版式")
                        .on_hover_text("把当前版式 ID 写入草稿。以后修改种子不再自动换版。")
                        .clicked()
                    {
                        layout["layout_id"] = json!(page.id);
                    }
                });
                Some(page)
            }
            Err(why) => {
                ui.colored_label(C::LIGHT_YELLOW, why);
                None
            }
        }
    }

    /// 只保护会依据预览写入的正文。原样打开、外接输入和无目录的原文编辑仍可用。
    /// 刷新时允许无关变化，但相同 ID 的轮廓或最终选中页改变后必须重新确认。
    pub(in crate::app::story) fn verify_change(
        &self,
        app: &App,
        node: &V,
        layout: &V,
        count: usize,
        seed: &str,
    ) -> Result<()> {
        if self.pages.is_empty() || self.overridden {
            return Ok(());
        }
        let seeded = self.seeded && layout["layout_id"] == format!("seeded:{count}");
        let selected = if seeded {
            self.pick(layout, count, seed).ok().map(|(page, _, _)| page)
        } else {
            self.fixed_page(layout, count)
        };
        if let Some(page) = selected {
            let fresh = Self::read(&app.catalog, app.g(), node);
            let now = if seeded {
                fresh
                    .pick(layout, count, seed)
                    .ok()
                    .map(|(page, _, _)| page)
            } else {
                fresh.fixed_page(layout, count)
            };
            ensure!(now == Some(page), "目录版式已变化，请重开分镜核对后再应用");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> V {
        let page = |id: &str, w: u32| {
            let points = json!([[0, 0], [1, 0], [1, 1]]);
            json!({"id":id,"name":id,"width":w,"height":1536,"panels":[points,points,points]})
        };
        json!({"MossJSONPage":{"input":{"required":{
            "json_text":["STRING",{}],"seed_override":["INT",{}],
            "layout_override":["STRING",{"better_cui_seeded_layout":true,
            "better_cui_layouts":[page("z_other",1024),page("catalog_3_straight_01",1024),page("a_small",512)]}]
        }}}})
    }

    /// 对照 Python 兼容包覆盖的 196 个固定 ID。用比目标 ID 小的记录数求种子，
    /// 不复用 pick 的排序。分别核对显式画幅和未填画幅两条路径。
    #[test]
    #[ignore = "需要含完整 Moss 版式目录的节点快照"]
    fn seeded_catalog_pages() -> Result<()> {
        let catalog = crate::compat::read_catalog(std::path::Path::new(
            &std::env::var_os("BETTER_CUI_STORY_CATALOG").context("缺少版式目录")?,
        ))?;
        let meta = &catalog["MossJSONPage"]["input"]["required"]["layout_override"][1];
        let pages = list(&meta["better_cui_layouts"]);
        ensure!(pages.len() == 196);
        let node = json!({"widgets_values":["{}", "", -1]});
        let palette = Palette::read(&catalog, &V::Null, &node);
        for page in pages {
            let n = list(&page["panels"]).len();
            for sized in [false, true] {
                let layout = if sized {
                    json!({"width":page["width"],"height":page["height"]})
                } else {
                    json!({})
                };
                let rank = pages
                    .iter()
                    .filter(|v| {
                        list(&v["panels"]).len() == n
                            && (!sized
                                || (v["width"] == page["width"] && v["height"] == page["height"]))
                            && text(&v["id"]) < text(&page["id"])
                    })
                    .count();
                let (selected, index, _) = palette
                    .pick(&layout, n, &rank.to_string())
                    .map_err(anyhow::Error::msg)?;
                ensure!(selected.id == text(&page["id"]) && index == rank + 1);
            }
        }
        println!("seeded_preview ids=196 size_filters=2 matches=392");
        Ok(())
    }

    #[test]
    fn seed_sort_size_overrides_and_broken_catalog() {
        let mut cat = catalog();
        let mut node = json!({"widgets_values":["{}", "", -1]});
        let layout = json!({"width":1024,"height":1536});
        let read = |n: &V| Palette::read(&cat, &V::Null, n);
        let mut p = read(&node);
        let first = p.straight(&layout, 3).unwrap();
        assert_eq!(first.id, "catalog_3_straight_01");
        assert!(p.straight(&layout, 4).is_none());
        assert!(p.straight(&json!({"width":512,"height":1536}), 3).is_none());
        p.query = "hidden".to_string();
        assert_eq!(
            p.pick(&layout, 3, "0").unwrap().0.id,
            "catalog_3_straight_01"
        );
        assert_eq!(
            p.pick(&layout, 3, "9007199254740991").unwrap().0.id,
            "z_other"
        );
        assert_eq!(p.pick(&json!({}), 3, "0").unwrap().0.id, "a_small");
        for seed in ["1.0", "-1", "9007199254740992", ""] {
            assert!(p.pick(&layout, 3, seed).is_err());
        }
        assert!(p.pick(&json!({"width":1024}), 3, "0").is_err());
        node["widgets_values"][2] = json!(1);
        assert_eq!(read(&node).pick(&layout, 3, "0").unwrap().0.id, "z_other");
        node["inputs"] = json!([{"name":"seed_override","link":42}]);
        assert!(read(&node).pick(&layout, 3, "0").is_err());
        assert!(read(&node).straight(&layout, 3).is_some());
        node["inputs"] = json!([{"name":"layout_override","link":42}]);
        assert!(read(&node).straight(&layout, 3).is_none());
        node["inputs"] = json!([]);
        node["widgets_values_named"] =
            json!({"json_text":"{}","layout_override":"","seed_override":0});
        assert!(read(&node).pick(&layout, 3, "0").is_err());
        node["widgets_values_named"]["layout_override"] = json!("x");
        assert!(read(&node).straight(&layout, 3).is_none());
        cat["MossJSONPage"]["input"]["required"]["layout_override"][1]["better_cui_layouts"][2]["id"] =
            json!("bad id");
        let invalid = Palette::read(&cat, &V::Null, &node);
        assert!(invalid.invalid && invalid.pages.is_empty());
    }

    #[test]
    fn seeded_preview_pin_straight_apply_undo_and_refresh() -> Result<()> {
        use super::super::super::tests::click;
        let mut app = App::new(
            parse(include_str!("../../../../examples/storyboard.json"))?,
            None,
            String::new(),
        );
        app.inspect_node("1")?;
        app.catalog = catalog();
        let doc = app.doc.clone();
        let ctx = egui::Context::default();
        app.open_story()?;
        app.story.as_mut().unwrap().numbers[0] = "2".into();
        for label in ["整页版式", "按种子选版", "定位当前", "固定预览版式"] {
            click(&ctx, &mut app, label, 950.);
        }
        let e = app.story.as_ref().unwrap();
        assert_eq!(e.data["layout"]["layout_id"], "z_other");
        assert_eq!(e.palette.query, "z_other");
        assert_eq!(app.doc, doc);
        click(&ctx, &mut app, "采用直格 01", 950.);
        let e = app.story.take().unwrap();
        assert_eq!(e.data["layout"]["layout_id"], "catalog_3_straight_01");
        app.catalog["MossJSONPage"]["input"]["required"]["layout_override"][1]["better_cui_layouts"]
            [1]["panels"][0][0][0] = json!(0.3);
        assert!(
            e.apply(&mut app)
                .unwrap_err()
                .to_string()
                .contains("目录版式已变化")
        );
        assert!(app.undo.is_empty() && app.doc == doc);
        app.catalog = catalog();
        e.apply(&mut app)?;
        assert_eq!(
            Editor::new(&app, 0)?.data["layout"]["layout_id"],
            "catalog_3_straight_01"
        );
        app.history(false);
        assert_eq!(app.doc, doc);
        Ok(())
    }
}
