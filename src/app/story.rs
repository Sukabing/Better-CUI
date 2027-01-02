//! MossJSONPage 的离线分镜编辑页。支持已识别的分镜、角色和对白结构，不推导
//! 插件特有的提示词、版式尺寸或执行输出。确认前草稿不写入文档和撤销栈。
use super::*;
use serde_json::value::RawValue;
use std::collections::HashSet;

mod layouts;
mod notes;
mod portable;
mod report;
mod structure;
use structure::Change;
const MAX: usize = 256 * 1024;

/// RawValue 借自同一个 JSON 字符串，按原始字节序拼接修改。空白、转义、
/// 未动的数值（包括大整数和 1.00）以及任何插件附加字段均保持原样。
fn splice(raw: &str, mut parts: Vec<(&RawValue, String)>) -> Result<String> {
    parts.sort_unstable_by_key(|(token, _)| token.get().as_ptr());
    let mut out = String::with_capacity(raw.len());
    let mut from = 0;
    for (token, replacement) in parts {
        let at = (token.get().as_ptr() as usize)
            .checked_sub(raw.as_ptr() as usize)
            .context("正文范围无效")?;
        out.push_str(raw.get(from..at).context("正文片段有重叠")?);
        out.push_str(&replacement);
        from = at + token.get().len();
    }
    out.push_str(raw.get(from..).context("正文结尾无效")?);
    Ok(out)
}

/// 仅递归访问改动过的字段。出场表长度变化时整体写回该数组，分镜换位
/// 则移动完整对象（含未知字段），保留两格之间的分隔符和缩进。
fn patch(raw: &str, old: &V, new: &V) -> Result<String> {
    if old == new {
        return Ok(raw.to_owned());
    }
    match (old, new) {
        // 较早的分镜省略 composition。显式补写时先按原始键集合拼接其他修改，
        // 最后只追加这个字段，避免整格重编码破坏插件扩展数字的精度和转义。
        (V::Object(a), V::Object(b))
            if a.contains_key("scene_en")
                && !a.contains_key("composition")
                && b.get("composition").is_some_and(V::is_string) =>
        {
            let mut existing = new.clone();
            let composition = existing
                .as_object_mut()
                .unwrap()
                .shift_remove("composition")
                .unwrap();
            let edited = patch(raw, old, &existing)?;
            let prefix = edited.strip_suffix('}').context("分镜对象结尾无效")?;
            Ok(format!(r#"{prefix},"composition":{composition}}}"#))
        }
        (V::Object(a), V::Object(b)) if a.keys().eq(b.keys()) => {
            let tokens: BTreeMap<String, &RawValue> = serde_json::from_str(raw)?;
            let mut changes = Vec::new();
            for (name, v) in b {
                if &a[name] != v {
                    let t = *tokens.get(name).context("正文缺少字段")?;
                    changes.push((t, patch(t.get(), &a[name], v)?));
                }
            }
            splice(raw, changes)
        }
        (V::Array(a), V::Array(b)) if a.len() == b.len() => {
            let tokens: Vec<&RawValue> = serde_json::from_str(raw)?;
            let mut changes = Vec::new();
            for (t, (left, right)) in tokens.into_iter().zip(a.iter().zip(b)) {
                if left != right {
                    changes.push((t, patch(t.get(), left, right)?));
                }
            }
            splice(raw, changes)
        }
        _ => Ok(serde_json::to_string(new)?),
    }
}

fn render(raw: &str, data: &V, order: &[usize]) -> Result<String> {
    let old: V = serde_json::from_str(raw)?;
    let edited = patch(raw, &old, data)?;
    if order.iter().copied().eq(0..order.len()) {
        return Ok(edited);
    }
    let root: BTreeMap<String, &RawValue> = serde_json::from_str(&edited)?;
    let panels = *root.get("panels").context("正文缺少分镜")?;
    let slots: Vec<&RawValue> = serde_json::from_str(panels.get())?;
    ensure!(
        order.len() == slots.len() && order.iter().collect::<HashSet<_>>().len() == order.len(),
        "分镜顺序无效"
    );
    let mut changes = Vec::new();
    for (slot, &j) in slots.iter().zip(order) {
        changes.push((
            *slot,
            slots.get(j).context("分镜序号越界")?.get().to_owned(),
        ));
    }
    let moved = splice(panels.get(), changes)?;
    splice(&edited, vec![(panels, moved)])
}

/// 仅在结构修改后的第一帧定位新内容，之后不干扰用户自己的滚动。
#[derive(Clone, Copy, PartialEq)]
enum Reveal {
    Panel,
    Line(usize),
}

pub(super) struct Editor {
    idx: usize,
    tab: u64,
    scope: Option<usize>,
    original: V,
    // 每次结构修改都产生新的草稿基线。original 始终保留打开时的节点，
    // 供撤销、冲突检查和最终写入使用。
    base: String,
    generation: u64,
    original_count: usize,
    reveal: Option<Reveal>,
    role_name: String,
    data: V,
    // 只重排索引。每格的文本焦点、滚动和输入法状态都跟随原始索引。
    order: Vec<usize>,
    selected: usize,
    actor: usize,
    layout: bool,
    palette: layouts::Palette,
    reports: Option<report::Review>,
    numbers: [String; 3],
    error: String,
    confirm: bool,
    portable: Option<portable::Draft>,
    review_layout: Option<V>,
    id: egui::Id,
    pub(super) frames: usize,
}

const NUMBERS: [&str; 3] = ["seed", "steps", "cfg"];
enum Action {
    Preview,
    ReviewNotes,
    CreateReviewed,
    Create,
    Back,
    Apply,
    Cancel,
}

/// 目录编译器按出场顺序解释相对人物框。先校验坐标和对应人数，
/// 再展示只读框，防止修改名单时把保留的框分给另一个人。
fn valid_boxes(panel: &V) -> bool {
    let Some(boxes) = panel["boxes"].as_array() else {
        return false;
    };
    let cast = list(&panel["actors"]);
    (1..=3).contains(&boxes.len())
        && boxes.len() == cast.len()
        && cast.iter().map(text).collect::<HashSet<_>>().len() == cast.len()
        && text(&panel["composition"]).trim().is_empty()
        && boxes.iter().all(|b| {
            let [x, y, right, bottom] = list(b) else { return false };
            let pair = |a: &V, b: &V| matches!((a.as_f64(), b.as_f64()), (Some(a), Some(b)) if 0. <= a && a < b && b <= 1.);
            pair(x, right) && pair(y, bottom)
        })
}

/// 原稿中的页码、概述、格标题与备注没有可靠的执行语义。允许查看和随格移动。
fn annotations(ui: &mut Ui, value: &V, keys: &[(&str, &str)]) {
    if keys.iter().any(|(k, _)| value.get(*k).is_some()) {
        ui.collapsing("原稿附注（只读）", |ui| {
            for (k, name) in keys {
                if let Some(v) = value.get(*k) {
                    ui.strong(*name);
                    ui.label(v.as_str().map_or_else(|| v.to_string(), str::to_owned));
                }
            }
            ui.weak("兼容节点尚未确认附注的含义，执行前需在原文中核对。");
        });
    }
}

fn check(data: &V) -> Result<()> {
    let roles = list(&data["characters"]);
    let panels = list(&data["panels"]);
    ensure!(
        (1..=128).contains(&roles.len()) && (1..=256).contains(&panels.len()),
        "需要 1–128 个角色和 1–256 格分镜"
    );
    let mut names = HashSet::new();
    for r in roles {
        let name = text(&r["name"]);
        ensure!(
            !name.trim().is_empty() && names.insert(name) && r["appearance"].is_string(),
            "角色需要唯一名称和外观文字"
        );
    }
    for p in panels {
        ensure!(
            p["scene_en"].is_string()
                && p.get("composition").is_none_or(V::is_string)
                && (p["actors"]
                    .as_array()
                    .is_some_and(|a| a.len() <= 128 && a.iter().all(V::is_string))
                    || (p["actors"] == "none"
                        && !names.contains("none")
                        && list(&p["lines"]).is_empty()
                        && text(&p["composition"]).trim().is_empty())),
            "分镜需要场景和出场名单，构图可省略或填写文字"
        );
        if p.get("boxes").is_some() {
            ensure!(
                valid_boxes(p) && list(&p["actors"]).iter().all(|a| names.contains(text(a))),
                "人物框需要与出场角色一一对应的归一化矩形，不能同时指定构图"
            );
        }
        if let Some(lines) = p.get("lines") {
            ensure!(
                lines.as_array().is_some_and(|v| v.len() <= 128
                    && v.iter()
                        .all(|l| l["speaker"].is_string() && l["text"].is_string())),
                "对白需要说话人和文字"
            );
        }
    }
    let layout = &data["layout"];
    ensure!(
        layout["style"].is_string()
            && layout["layout_id"].is_string()
            && NUMBERS.iter().all(|k| layout[*k].is_number()),
        "版式缺少标准字段"
    );
    Ok(())
}

fn local(n: &V) -> bool {
    crate::multiline::json_page(n) && n["inputs"][0]["link"].is_null()
}

impl Editor {
    fn new(app: &App, idx: usize) -> Result<Self> {
        let n = &app.g()["nodes"][idx];
        ensure!(local(n), "需要未接线的 JSON 正文");
        let raw = text(&n["widgets_values"][0]);
        ensure!(raw.len() <= MAX, "正文超过 256 KiB，请使用原文编辑");
        let data: V = serde_json::from_str(raw)
            .map_err(|e| anyhow::anyhow!("JSON 第 {} 行无法解析", e.line()))?;
        check(&data)?;
        let order = (0..list(&data["panels"]).len()).collect();
        let numbers = NUMBERS.map(|k| data["layout"][k].to_string());
        // 每次进入都分配新 ID，防止上次取消的文本被编辑框自己的撤销历史带回。
        Ok(Self {
            idx,
            tab: app.tabs.id(),
            scope: app.sub,
            original: n.clone(),
            base: raw.to_owned(),
            generation: 0,
            original_count: list(&data["panels"]).len(),
            reveal: None,
            role_name: String::new(),
            reports: report::Review::read(app.g(), n, &data),
            data,
            order,
            selected: 0,
            actor: 0,
            layout: false,
            palette: layouts::Palette::read(&app.catalog, app.g(), n),
            numbers,
            error: String::new(),
            confirm: false,
            portable: None,
            review_layout: None,
            id: egui::Id::unique(("story", rand::random::<u64>())),
            frames: 0,
        })
    }

    /// 只用于原生窗口的 --probe。每帧交替显示两种侧栏，同时翻动分镜，
    /// 让测量包含字体、布局和光栅化更新。绝不轮换正文或写入撤销栈。
    pub(super) fn animate(&mut self) {
        self.selected = self.frames % self.order.len();
        self.actor = (self.frames / 2) % list(&self.data["characters"]).len();
        self.layout = self.frames % 2 == 1;
    }

    fn dirty(&self) -> bool {
        !self.order.iter().copied().eq(0..self.order.len())
            || NUMBERS.iter().enumerate().any(|(j, k)| {
                serde_json::from_str::<V>(&self.numbers[j]).ok().as_ref()
                    != Some(&self.data["layout"][*k])
            })
            || serde_json::from_str::<V>(text(&self.original["widgets_values"][0]))
                .ok()
                .as_ref()
                != Some(&self.data)
    }

    /// 数字以字符串编辑，提交时才解析，避免种子经过 f64。应用前再校验
    /// 原节点身份及接线。任何失败都保留草稿，绝不覆盖用户后来修改的文本。
    fn apply(&self, app: &mut App) -> Result<()> {
        let n = &app.g()["nodes"][self.idx];
        ensure!(
            app.tabs.id() == self.tab && app.sub == self.scope && n == &self.original && local(n),
            "目标已变化，不能覆盖原节点"
        );
        let meta = crate::controls::editor_meta(n, &app.catalog);
        let fields = prompt::editor_names(subgraphs(&app.doc), n, meta);
        ensure!(
            fields == ["json_text", "layout_override", "seed_override"],
            "控件版本不匹配"
        );
        let mut next = self.data.clone();
        for (j, k) in NUMBERS.iter().enumerate() {
            let value: V = serde_json::from_str(self.numbers[j].trim())
                .map_err(|_| anyhow::anyhow!("{k} 不是有效数字"))?;
            ensure!(
                value.is_i64() || value.is_u64() || (*k == "cfg" && value.is_number()),
                "请核对 {k} 的数字类型"
            );
            next["layout"][*k] = value;
        }
        // 原有出场名单也可能包含临时角色。新增角色后须能再次打开编辑器。
        check(&next)?;
        if self.dirty() {
            self.palette.verify_change(
                app,
                n,
                &next["layout"],
                self.order.len(),
                &self.numbers[0],
            )?;
        }
        let source = text(&n["widgets_values"][0]);
        let body = render(&self.base, &next, &self.order)?;
        ensure!(body.len() <= MAX, "编辑后超过 256 KiB，请缩短内容");
        next["panels"] = V::Array(
            self.order
                .iter()
                .map(|&i| next["panels"][i].clone())
                .collect(),
        );
        ensure!(
            serde_json::from_str::<V>(&body)? == next,
            "回读分镜失败，未修改工作流"
        );
        // 先添加后删除同一格可能只改变了数组分隔空白，不制造无意义的撤销记录。
        if body != source && serde_json::from_str::<V>(source)? != next {
            let mut node = n.clone();
            node["widgets_values"][0] = V::String(body);
            app.apply_widgets(self.idx, node, &fields)?;
            app.status = "分镜已应用 · Ctrl+Z 撤销".into();
        }
        Ok(())
    }
}

/// 同一个模板的文本框按原始格号隔离输入法和撤销状态。单行字段也保留
/// 原文中的转义与空格，用户没有改动时不触发重新编码。
fn field(ui: &mut Ui, label: &str, value: &mut V, rows: usize) {
    if let V::String(s) = value {
        ui.label(RichText::new(label).strong().color(BLUE));
        let editor = if rows == 1 {
            egui::TextEdit::singleline(s)
        } else {
            egui::TextEdit::multiline(s).desired_rows(rows)
        };
        ui.add(
            editor
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::same(9)),
        );
        ui.add_space(8.);
    }
}

impl Editor {
    fn navigation(&mut self, ui: &mut Ui, pending: &mut Option<Change>) {
        ui.horizontal(|ui| {
            ui.heading("分镜顺序");
            ui.weak(format!("{} 格", self.order.len()));
        });
        ui.horizontal_wrapped(|ui| {
            let allow = self.order.len() < 256;
            if ui
                .add_enabled(allow, Button::new("新增分镜"))
                .on_hover_text("在当前格后插入空白分镜")
                .clicked()
            {
                *pending = Some(Change::InsertPanel);
            }
            if ui
                .add_enabled(allow, Button::new("复制本格"))
                .on_hover_text("连同出场角色、对白和扩展字段复制到下一格")
                .clicked()
            {
                *pending = Some(Change::CopyPanel);
            }
            ui.add_enabled_ui(self.order.len() > 1, |ui| {
                ui.menu_button("删除本格…", |ui| {
                    ui.label(format!("移除第 {} 格及本格对白？", self.selected + 1));
                    if ui.button("确认删格").clicked() {
                        *pending = Some(Change::DeletePanel);
                        ui.close();
                    }
                });
            });
        });
        if self.order.len() != self.original_count {
            ui.colored_label(C::LIGHT_YELLOW, "格数已变。请在「整页版式」核对版式 ID。");
        }
        ui.add_space(8.);
        for (j, &i) in self.order.iter().enumerate() {
            let p = &self.data["panels"][i];
            let caption = text(&p["scene_en"])
                .lines()
                .next()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("空白分镜");
            let label = format!(
                "{:02}   {}",
                j + 1,
                caption.chars().take(60).collect::<String>()
            );
            let slot = ui.add_sized(
                [ui.available_width(), 40.],
                Button::selectable(j == self.selected, label).truncate(),
            );
            if slot.clicked() {
                self.selected = j;
                self.reveal = Some(Reveal::Panel);
            }
            if j == self.selected && self.reveal == Some(Reveal::Panel) {
                slot.scroll_to_me(None);
            }
            ui.add_space(3.);
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.selected > 0, Button::new("上移一格"))
                .clicked()
            {
                self.order.swap(self.selected, self.selected - 1);
                self.selected -= 1;
            }
            if ui
                .add_enabled(
                    self.selected + 1 < self.order.len(),
                    Button::new("下移一格"),
                )
                .clicked()
            {
                self.order.swap(self.selected, self.selected + 1);
                self.selected += 1;
            }
        });
        ui.add_space(12.);
        ui.weak("移动时，构图、出场角色和对白一起移动。");
    }

    fn scene(&mut self, ui: &mut Ui, pending: &mut Option<Change>) {
        let i = self.order[self.selected];
        let heading = ui.heading(format!("第 {:02} 格", self.selected + 1));
        if self.reveal == Some(Reveal::Panel) {
            heading.scroll_to_me(None);
        }
        ui.add_space(10.);
        let names: Vec<String> = list(&self.data["characters"])
            .iter()
            .map(|c| text(&c["name"]).to_owned())
            .collect();
        let panel = &mut self.data["panels"][i];
        ui.push_id(("panel", self.generation, i), |ui| {
            field(ui, "场景描述", &mut panel["scene_en"], 6);
            annotations(ui, panel, &[("title","格标题"),("note","备注")]);
            if panel["actors"] == "none" {
                // 旧报告明确将这类无对白格标为无人物。打开与保存时保留原字符串。
                ui.weak("无人物。若要安排出场或对白，先改为角色名单。");
                if ui.button("改为出场名单").clicked() {
                    panel["actors"] = json!([]);
                }
                return;
            }
            let boxed = panel.get("boxes").is_some();
            // 通过可变索引读取缺失键会自动插入 null。仅当用户输入后才写入新键。
            if boxed {
                ui.weak("自定义人物框与出场顺序已绑定，请在原文中同步修改。兼容节点需显式选择目录版式。");
                for (actor, rect) in list(&panel["actors"]).iter().zip(list(&panel["boxes"])) {
                    ui.label(format!("{} · {rect}",text(actor)));
                }
            } else if let Some(value) = panel.get_mut("composition") {
                field(ui, "构图", value, 1);
            } else {
                let mut value = V::String(String::new());
                field(ui, "构图", &mut value, 1);
                if !text(&value).is_empty() {
                    panel["composition"] = value;
                }
            }
            ui.label(RichText::new("出场角色").strong().color(BLUE));
            let actors = panel["actors"].as_array_mut().unwrap();
            ui.horizontal_wrapped(|ui| {
                for name in &names {
                    let mut on = actors.iter().any(|a| a == name);
                    let allowed = !boxed && (on || actors.len() < 128);
                    if ui
                        .add_enabled(allowed, egui::Checkbox::new(&mut on, name))
                        .on_disabled_hover_text(if boxed { "请在原文中同时修改名单和人物框" } else { "已达到 128 人上限，请先移除其他出场角色" })
                        .changed()
                    {
                        if on {
                            actors.push(V::String(name.clone()));
                        } else {
                            actors.retain(|a| a != name);
                        }
                    }
                }
            });
            // 未在角色表登记的名字可能是旁白或扩展语法，不能随其他操作删除。
            if actors.iter().any(|v| !names.iter().any(|s| v == s)) {
                ui.weak("有未登记的出场名称，已保留原值。");
            }
            ui.add_space(14.);
            ui.separator();
            ui.add_space(6.);
            let count = list(&panel["lines"]).len();
            ui.horizontal(|ui| {
                ui.strong(format!("对白  {count}"));
                if ui
                    .add_enabled(count < 128, Button::new("新增对白"))
                    .clicked()
                {
                    *pending = Some(Change::AddLine);
                }
            });
            if list(&panel["lines"]).is_empty() {
                ui.weak("本格没有对白。");
            } else if let Some(lines) = panel.get_mut("lines").and_then(V::as_array_mut) {
                for (j, line) in lines.iter_mut().enumerate() {
                    let row = ui.push_id(j, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.weak(format!("第 {} 行", j + 1));
                            if ui.add_enabled(j > 0, Button::new("上移")).clicked() {
                                *pending = Some(Change::MoveLine(j, j - 1));
                            }
                            if ui.add_enabled(j + 1 < count, Button::new("下移")).clicked() {
                                *pending = Some(Change::MoveLine(j, j + 1));
                            }
                            ui.menu_button("移除对白…", |ui| {
                                if ui.button("确认移除本行").clicked() {
                                    *pending = Some(Change::DeleteLine(j));
                                    ui.close();
                                }
                            });
                        });
                        field(ui, "说话人", &mut line["speaker"], 1);
                        field(ui, "内容", &mut line["text"], 2);
                    });
                    if self.reveal == Some(Reveal::Line(j)) {
                        row.response.scroll_to_me(None);
                    }
                }
            }
        });
    }

    fn side(&mut self, ui: &mut Ui, pending: &mut Option<Change>) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.layout, false, RichText::new("角色设定").size(17.));
            ui.selectable_value(&mut self.layout, true, RichText::new("整页版式").size(17.));
        });
        ui.add_space(12.);
        if self.layout {
            annotations(
                ui,
                &self.data,
                &[("page_no", "页码"), ("page_summary", "概述")],
            );
            if let Some(reports) = &self.reports {
                reports.show(ui);
            }
            let layout = &mut self.data["layout"];
            self.palette.show(
                ui,
                layout,
                self.order.len(),
                self.selected,
                &self.numbers[0],
            );
            field(ui, "风格", &mut layout["style"], 1);
            field(ui, "版式 ID", &mut layout["layout_id"], 1);
            for (j, caption) in ["种子", "步数", "CFG"].iter().enumerate() {
                ui.label(RichText::new(*caption).strong().color(BLUE));
                ui.add(
                    egui::TextEdit::singleline(&mut self.numbers[j])
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::same(9)),
                );
                ui.add_space(8.);
            }
            ui.weak("只修改正文里的版式，不更改节点外层的覆盖参数。");
        } else {
            ui.horizontal_wrapped(|ui| {
                for (i, role) in list(&self.data["characters"]).iter().enumerate() {
                    ui.selectable_value(&mut self.actor, i, text(&role["name"]));
                }
            });
            ui.add_space(12.);
            let count = list(&self.data["characters"]).len();
            let in_use = self.role_in_use();
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.role_name)
                        .hint_text("新角色名")
                        .char_limit(128)
                        .desired_width(132.),
                );
                let named = !self.role_name.trim().is_empty();
                if ui
                    .add_enabled(named && count < 128, Button::new("新增角色"))
                    .clicked()
                {
                    *pending = Some(Change::AddRole(self.role_name.clone()));
                }
                if ui
                    .add_enabled(named, Button::new("改名"))
                    .on_hover_text("同步所有出场名单和同名说话人，保留正文")
                    .clicked()
                {
                    *pending = Some(Change::RenameRole(self.role_name.clone()));
                }
                ui.add_enabled_ui(count > 1 && !in_use, |ui| {
                    ui.menu_button("删除角色…", |ui| {
                        if ui.button("确认删除角色").clicked() {
                            *pending = Some(Change::DeleteRole);
                            ui.close();
                        }
                    });
                })
                .response
                .on_disabled_hover_text(
                    "至少保留一个角色。要删除已出场的角色，请先移除其出场和说话人引用。",
                );
            });
            ui.add_space(8.);
            let role = &mut self.data["characters"][self.actor];
            ui.push_id(("role", self.generation, self.actor), |ui| {
                field(ui, "外观描述", &mut role["appearance"], 10);
            });
            ui.weak("此角色设定由所有分镜共用。");
        }
    }

    fn show(&mut self, ui: &mut Ui) -> Option<Action> {
        if let Some(draft) = &mut self.portable {
            return draft.show(ui, self.id, &self.error);
        }
        if self.review_layout.is_some() {
            return notes::show(self, ui);
        }
        let mut decision = None;
        // 所有列绘制完后再改动数组，避免同一帧中不同面板使用不同的角色或分镜下标。
        let mut pending = None;
        self.frames += 1;
        egui::CentralPanel::default().show(ui, |ui| {
            ui.push_id(self.id, |ui| {
                ui.spacing_mut().item_spacing = vec2(9., 8.);
                ui.horizontal_wrapped(|ui| {
                    ui.heading("分镜编辑");
                    ui.weak(format!("MossJSONPage   #{}", key(&self.original["id"])));
                    if self.scope.is_none() && !self.confirm && ui.button("预览原生副本…")
                        .on_hover_text("查看本地生成的提示词和固定参数。生成副本需要原生节点目录，不会提交任务。").clicked(){
                        decision=Some(Action::Preview);
                    }
                    if self.scope.is_none() && !self.confirm && notes::present(&self.data)
                        && ui.button("预览附注副本…").on_hover_text("逐项核对兼容节点无法解释的附注，选版后仅创建新标签。").clicked() {
                        decision = Some(Action::ReviewNotes);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                Button::new("应用到节点")
                                    .fill(C::from_rgb(44, 97, 195))
                                    .min_size(vec2(112., 31.)),
                            )
                            .clicked()
                        {
                            decision = Some(Action::Apply);
                        }
                        if ui.button("返回画布").clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            if self.dirty() {
                                self.confirm = true;
                            } else {
                                decision = Some(Action::Cancel);
                            }
                        }
                    });
                });
                ui.separator();
                if self.confirm {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(C::LIGHT_YELLOW, "放弃未应用的分镜修改？");
                        if ui.button("继续编辑").clicked() {
                            self.confirm = false;
                        }
                        if ui.button("放弃并返回").clicked() {
                            decision = Some(Action::Cancel);
                        }
                    });
                }
                if !self.error.is_empty() {
                    ui.colored_label(C::LIGHT_RED, &self.error);
                }
                ui.weak("离线草稿   ·   应用后可用 Ctrl+Z 撤销整次修改   ·   不会自动保存或运行");
                let wide = ui.available_width() >= 860.;
                let frame = egui::Frame::new()
                    .fill(C::from_rgb(38, 41, 49))
                    .inner_margin(16)
                    .corner_radius(8);
                if wide {
                    let width = ui.available_width();
                    let height = ui.available_height();
                    ui.horizontal_top(|ui| {
                        for (i, fraction) in [0.23, 0.45, 0.32].iter().enumerate() {
                            ui.allocate_ui_with_layout(
                                vec2(fraction * (width - 20.), height),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    frame.show(ui, |ui| {
                                        ui.set_min_size(ui.available_size());
                                        egui::ScrollArea::vertical()
                                            .id_salt(i)
                                            .auto_shrink([false, false])
                                            .show(ui, |ui| match i {
                                                0 => self.navigation(ui, &mut pending),
                                                1 => self.scene(ui, &mut pending),
                                                _ => self.side(ui, &mut pending),
                                            });
                                    });
                                },
                            );
                        }
                    });
                } else {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        self.navigation(ui, &mut pending);
                        ui.separator();
                        self.scene(ui, &mut pending);
                        ui.separator();
                        self.side(ui, &mut pending);
                    });
                }
            });
        });
        self.reveal = None;
        if let Some(change) = pending {
            if let Err(e) = self.restructure(change) {
                self.error = e.to_string();
            }
            ui.ctx().request_repaint();
            return None;
        }
        decision
    }
}

impl App {
    pub(crate) fn open_story(&mut self) -> Result<()> {
        let idx = *self.canvas.selected.last().context("请先选择分镜节点")?;
        ensure!(!self.busy && self.story.is_none(), "请先结束当前操作");
        self.story = Some(Editor::new(self, idx)?);
        Ok(())
    }

    pub(super) fn story_view(&mut self, ui: &mut Ui) -> bool {
        let Some(mut editor) = self.story.take() else {
            return false;
        };
        self.gallery.hover_video(ui.ctx(), None);
        if self.working() {
            ui.ctx().request_repaint_after(Duration::from_millis(40));
        }
        let action = editor.show(ui);
        if action.is_some() {
            ui.ctx().request_repaint();
        }
        match action {
            Some(Action::Cancel) => {}
            Some(Action::Back) => {
                editor.portable = None;
                editor.review_layout = None;
                editor.error.clear();
                self.story = Some(editor);
            }
            Some(Action::ReviewNotes) => {
                editor.error.clear();
                match notes::begin(&editor, self) {
                    Ok(layout) => editor.review_layout = Some(layout),
                    Err(err) => editor.error = err.to_string(),
                }
                self.story = Some(editor);
            }
            Some(Action::CreateReviewed) => {
                if let Err(err) = notes::create(&editor, self) {
                    editor.error = err.to_string();
                    self.story = Some(editor);
                }
            }
            Some(Action::Preview) => {
                editor.error.clear();
                match portable::Draft::new(&editor, self) {
                    Ok(draft) => editor.portable = Some(draft),
                    Err(e) => editor.error = e.to_string(),
                }
                self.story = Some(editor);
            }
            Some(Action::Create) => {
                if let Err(e) = portable::create_tab(&editor, self) {
                    editor.error = e.to_string();
                    self.story = Some(editor);
                }
            }
            Some(Action::Apply) => {
                if let Err(e) = editor.apply(self) {
                    editor.error = e.to_string();
                    self.story = Some(editor);
                }
            }
            None => self.story = Some(editor),
        }
        true
    }
}

impl Editor {
    pub(super) fn may_leave(&self) -> bool {
        (!self.dirty() && self.portable.is_none())
            || rfd::MessageDialog::new()
                .set_title("分镜编辑")
                .set_description("分镜修改尚未应用。放弃修改并退出？")
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()
                == rfd::MessageDialogResult::Yes
    }
}

#[cfg(test)]
mod tests;
