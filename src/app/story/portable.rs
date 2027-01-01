//! 将分镜展开为普通 ComfyUI 文本和数值节点。生成策略、尺寸和固定种子
//! 全部在创建前展示；不冒充插件输出，不提交任务，也不让副本继承文件路径。
use super::*;
use std::fmt::Write as _;

const PORTS: [(&str, &str); 8] = [
    ("PROMPT", "STRING"),
    ("WIDTH", "INT"),
    ("HEIGHT", "INT"),
    ("SEED", "INT"),
    ("STEPS", "INT"),
    ("CFG", "FLOAT"),
    ("REPORT", "STRING"),
    ("NEGATIVE", "STRING"),
];

/// 生成一种可人工检查、修改的叙述格式。只读取已验证的字段，
/// 未登记的出场名单仍照写。角色描述只列一次，避免按格数放大长正文。
fn describe(data: &V) -> Result<String> {
    let layout = &data["layout"];
    let panels = list(&data["panels"]);
    let mut out = format!(
        "A single comic page with {} panels in reading order.\nLayout: {}\nStyle: {}\n\nCharacters:\n",
        panels.len(),
        text(&layout["layout_id"]),
        text(&layout["style"])
    );
    for role in list(&data["characters"]) {
        writeln!(
            out,
            "- {}: {}",
            text(&role["name"]),
            text(&role["appearance"])
        )?;
    }
    for (i, panel) in panels.iter().enumerate() {
        writeln!(
            out,
            "\nPanel {}\nScene: {}\nComposition: {}",
            i + 1,
            text(&panel["scene_en"]),
            text(&panel["composition"])
        )?;
        let actors = list(&panel["actors"]);
        if !actors.is_empty() {
            writeln!(
                out,
                "Characters: {}",
                actors.iter().map(text).collect::<Vec<_>>().join(", ")
            )?;
        }
        for line in list(&panel["lines"]) {
            writeln!(out, "{}: “{}”", text(&line["speaker"]), text(&line["text"]))?;
        }
    }
    ensure!(out.len() <= MAX, "生成的提示词超过 256 KiB");
    Ok(out)
}

/// 仅把直接下游同名控件保存的备用值当作建议。多个下游值冲突时留空。
/// 不从版式名、旧报告或当前模型猜测实际宽高。
fn dimension(doc: &V, node: &V, slot_index: usize, field: &str) -> String {
    let mut candidates = HashSet::new();
    for l in list(&doc["links"]) {
        if key(slot(l, 1)) != key(&node["id"]) || slot(l, 2) != slot_index {
            continue;
        }
        if let Some(dst) = list(&doc["nodes"])
            .iter()
            .find(|n| key(&n["id"]) == key(slot(l, 3)))
            && let Ok(i) = port(l, 4)
            && dst["inputs"][i]["name"] == field
            && dst["inputs"][i]["type"] == "INT"
            && let Some(v) = dst["widgets_values_named"][field].as_u64()
        {
            candidates.insert(v);
        }
    }
    if candidates.len() == 1 {
        candidates.into_iter().next().unwrap().to_string()
    } else {
        String::new()
    }
}

/// 即使后端也注册了这个类，副本仍要求已知端口布局。源端有外接输入、
/// 悬空线或不一致的具名值时，不能把本地草稿当成真实运行参数。
fn validate(e: &Editor, a: &App) -> Result<()> {
    ensure!(
        e.tab == a.tabs.id()
            && e.scope.is_none()
            && a.sub.is_none()
            && !a.busy
            && a.doc["nodes"][e.idx] == e.original,
        "画布或原分镜已变化，请返回后重开"
    );
    ensure!(!e.dirty(), "请先应用分镜修改，再重新打开分镜编辑");
    // 通用文字模板不承载坐标和历史扩展语义。必须让用户决定如何处理，不能静默舍弃。
    ensure!(
        e.data.get("page_no").is_none()
            && e.data.get("page_summary").is_none()
            && list(&e.data["panels"])
                .iter()
                .all(|p| ["boxes", "title", "note"]
                    .iter()
                    .all(|k| p.get(*k).is_none())),
        "通用文字副本无法保留人物框或页格附注，请先在原文中核对"
    );
    let n = &e.original;
    ensure!(
        local(n)
            && n["mode"].as_i64().unwrap_or(0) == 0
            && list(&n["inputs"]).iter().all(|p| p["link"].is_null()),
        "只支持启用且输入未接线的分镜节点"
    );
    if let Some(named) = n.get("widgets_values_named") {
        ensure!(
            named.as_object().is_some_and(|o| o.len() == 3)
                && list(&n["inputs"])
                    .iter()
                    .enumerate()
                    .all(|(i, p)| named[text(&p["name"])] == n["widgets_values"][i]),
            "分镜具名参数与数组不一致"
        );
    }
    ensure!(
        text(&n["widgets_values"][1]).trim().is_empty(),
        "请先核对并清空外层版式覆盖，副本采用正文版式"
    );
    ensure!(
        list(&n["outputs"]).len() == PORTS.len()
            && PORTS.iter().enumerate().all(|(i, &(name, kind))| {
                let p = &n["outputs"][i];
                p["name"] == name
                    && p["type"] == kind
                    && (p["slot_index"].is_null() || p["slot_index"] == i)
            }),
        "分镜输出名称、顺序或类型不匹配"
    );
    let id = key(&n["id"]);
    ensure!(
        list(&a.doc["nodes"])
            .iter()
            .filter(|x| key(&x["id"]) == id)
            .count()
            == 1
            && !list(&a.doc["floatingLinks"])
                .iter()
                .any(|l| key(slot(l, 1)) == id || key(slot(l, 3)) == id),
        "分镜编号重复或存在悬空连线"
    );
    verify_links(&a.doc)?;
    Ok(())
}

pub(super) struct Draft {
    prompt: String,
    negative: String,
    numbers: [String; 5],
    connected: [bool; 8],
    panels: usize,
    override_seed: bool,
    discard: bool,
}

impl Draft {
    pub(super) fn new(e: &Editor, a: &App) -> Result<Self> {
        validate(e, a)?;
        let n = &e.original;
        let external = &n["widgets_values"][2];
        ensure!(
            external.as_u64().is_some() || external == -1,
            "未知的种子覆盖设置"
        );
        let override_seed = external != -1;
        let layout = &e.data["layout"];
        let seed = if override_seed {
            external
        } else {
            &layout["seed"]
        };
        Ok(Self {
            prompt: describe(&e.data)?,
            negative: String::new(),
            numbers: [
                dimension(&a.doc, n, 1, "width"),
                dimension(&a.doc, n, 2, "height"),
                seed.to_string(),
                layout["steps"].to_string(),
                layout["cfg"].to_string(),
            ],
            connected: std::array::from_fn(|i| !list(&n["outputs"][i]["links"]).is_empty()),
            panels: list(&e.data["panels"]).len(),
            override_seed,
            discard: false,
        })
    }

    /// 生成器把数值作为 JSON 数字传给后端。超过浏览器精确整数范围的种子
    /// 不能静默截断；保留编辑框中的十进制原文，请用户选一个可互通的值。
    fn parameters(&self) -> Result<[V; 6]> {
        ensure!(
            !self.prompt.trim().is_empty()
                && self.prompt.len() <= MAX
                && self.negative.len() <= MAX,
            "请填写提示词，每段最多 256 KiB"
        );
        ensure!(
            self.connected.iter().any(|x| *x),
            "本页没有输出连线，请先连接下游"
        );
        ensure!(
            !self.connected[7] || !self.negative.trim().is_empty(),
            "请为已接线的 NEGATIVE 填写负面提示词"
        );
        let integer = |i: usize, min: u64, max: u64| -> Result<u64> {
            self.numbers[i]
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|v| (min..=max).contains(v))
                .with_context(|| format!("{} 需要 {min} 到 {max} 的整数", PORTS[i + 1].0))
        };
        let w = integer(0, 1, 16384)?;
        let h = integer(1, 1, 16384)?;
        let seed = integer(2, 0, (1u64 << 53) - 1)?;
        let steps = integer(3, 1, 10000)?;
        let cfg = self.numbers[4]
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| (0.0..=100.).contains(v))
            .context("CFG 需要 0 到 100 的数值")?;
        let report = format!(
            "Better-CUI · 分镜副本 · {} 格 · {w}×{h}\nseed={seed} steps={steps} cfg={cfg}",
            self.panels
        );
        Ok([
            json!(w),
            json!(h),
            json!(seed),
            json!(steps),
            json!(cfg),
            V::String(report),
        ])
    }

    /// 仅在确认时复制正文。每次输入、光标闪动和重绘都只解析五个数字。
    fn values(&self) -> Result<[V; 8]> {
        let [w, h, seed, steps, cfg, report] = self.parameters()?;
        Ok([
            json!(self.prompt),
            w,
            h,
            seed,
            steps,
            cfg,
            report,
            json!(self.negative),
        ])
    }

    fn prompts(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading("整页提示词");
            ui.weak(format!("{} 格分镜 · 可直接编辑", self.panels));
        });
        ui.add_space(6.);
        let rows = ((ui.available_height() - if self.connected[7] { 140. } else { 36. })
            / ui.text_style_height(&egui::TextStyle::Body))
        .clamp(12., 60.) as usize;
        ui.add(
            egui::TextEdit::multiline(&mut self.prompt)
                .desired_width(f32::INFINITY)
                .desired_rows(rows)
                .margin(12.),
        );
        if self.connected[7] {
            ui.label("负面提示词 · 请手动填写");
            ui.add(
                egui::TextEdit::multiline(&mut self.negative)
                    .desired_width(f32::INFINITY)
                    .desired_rows(3),
            );
        }
    }

    fn settings(&mut self, ui: &mut Ui) {
        ui.heading("固定参数");
        ui.add_space(8.);
        // Grid 首次测量会按最短数值锁定列宽，换成长种子后可能只剩三位可见。
        // 用固定标签列，将其余宽度全部交给十进制编辑框。
        for (field, label) in self
            .numbers
            .iter_mut()
            .zip(["宽", "高", "种子", "步数", "CFG"])
        {
            ui.horizontal(|ui| {
                ui.add_sized([48., 28.], egui::Label::new(label));
                let width = ui.available_width().clamp(80., 275.);
                ui.add_sized(
                    [width, 30.],
                    egui::TextEdit::singleline(field).desired_width(width),
                );
            });
        }
        ui.add_space(8.);
        ui.weak("宽高参考直接下游的备用值，请核对。");
        ui.weak(if self.override_seed {
            "种子来自外层覆盖，步数与 CFG 来自正文。"
        } else {
            "种子、步数与 CFG 来自正文。"
        });
        ui.add_space(12.);
        ui.separator();
        ui.heading("已连接的输出");
        ui.horizontal_wrapped(|ui| {
            for (&(name, _), on) in PORTS.iter().zip(self.connected) {
                if on {
                    ui.colored_label(C::LIGHT_BLUE, name);
                }
            }
        });
        ui.add_space(10.);
        match self.parameters() {
            Ok(v) if self.connected[6] => {
                ui.strong("报告预览");
                ui.label(text(&v[5]));
            }
            Err(e) => {
                ui.colored_label(C::LIGHT_YELLOW, e.to_string());
            }
            _ => {}
        }
        ui.add_space(14.);
        ui.separator();
        ui.weak("原工作流保留在原标签。创建需要原生节点目录，不会自动运行或保存。分享副本前请核对文字。");
    }

    pub(super) fn show(&mut self, ui: &mut Ui, id: egui::Id, error: &str) -> Option<Action> {
        egui::CentralPanel::default()
            .show(ui, |ui| {
                ui.push_id((id, "portable"), |ui| self.body(ui, error))
                    .inner
            })
            .inner
    }

    fn body(&mut self, ui: &mut Ui, error: &str) -> Option<Action> {
        let mut decision = None;
        ui.spacing_mut().item_spacing = vec2(10., 8.);
        ui.horizontal_wrapped(|ui| {
            ui.heading("原生分镜副本");
            if ui.button("返回分镜").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                self.discard = true;
            }
            if self.discard {
                if ui.button("继续核对").clicked() {
                    self.discard = false;
                }
                if ui.button("放弃副本草稿").clicked() {
                    decision = Some(Action::Back);
                }
            } else {
                let button = Button::new("在新标签创建副本")
                    .fill(C::from_rgb(44, 97, 195))
                    .min_size(vec2(145., 32.));
                if ui.add_enabled(self.parameters().is_ok(), button).clicked() {
                    decision = Some(Action::Create);
                }
            }
        });
        let hint = concat!(
            "Rust 按分镜生成文字和报告，可能与原插件不同。",
            "副本只保留接线所需的固定值，不含可编辑分镜。"
        );
        ui.colored_label(C::LIGHT_YELLOW, hint);
        if !error.is_empty() {
            ui.colored_label(C::LIGHT_RED, error);
        }
        ui.separator();
        let frame = egui::Frame::new()
            .fill(C::from_rgb(38, 41, 49))
            .inner_margin(16)
            .corner_radius(8);
        if ui.available_width() < 860. {
            egui::ScrollArea::vertical().show(ui, |ui| {
                self.settings(ui);
                ui.separator();
                self.prompts(ui);
            });
        } else {
            let size = ui.available_size();
            ui.horizontal_top(|ui| {
                for (i, width) in [size.x - 364., 354.].into_iter().enumerate() {
                    ui.allocate_ui_with_layout(
                        vec2(width, size.y),
                        Layout::top_down(Align::Min),
                        |ui| {
                            frame.show(ui, |ui| {
                                ui.set_min_size(ui.available_size());
                                egui::ScrollArea::vertical()
                                    .id_salt(i)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        if i == 0 {
                                            self.prompts(ui);
                                        } else {
                                            self.settings(ui);
                                        }
                                    });
                            });
                        },
                    );
                }
            });
        }
        decision
    }
}

/// 从目录实际创建节点，不能仅凭类型名推断后端兼容。整数后的生成策略
/// 必须固定，否则排队时可能意外改变宽高或步数。
fn primitive(catalog: &V, port_index: usize, value: &V, at: [f32; 2]) -> Result<V> {
    let (name, kind) = PORTS[port_index];
    let class = match kind {
        "INT" => "PrimitiveInt",
        "FLOAT" => "PrimitiveFloat",
        _ => "PrimitiveStringMultiline",
    };
    let m = &catalog[class];
    ensure!(
        m["input"]["required"]["value"][0] == kind
            && m["output"] == json!([kind])
            && m["output_is_list"][0] != true
            && m["output_node"] != true,
        "缺少兼容的 {class}，请连接后端或载入目录"
    );
    let mut n = prompt::create(class, m, at);
    let fields = prompt::names(&n, m);
    ensure!(
        fields == ["value"] || (kind == "INT" && fields == ["value", "control_after_generate"]),
        "请检查 {class} 控件版本"
    );
    n["widgets_values"][0] = value.clone();
    if fields.len() == 2 {
        n["widgets_values"][1] = json!("fixed");
    }
    n["title"] = json!(format!("分镜 · {name}"));
    n["size"] = json!([
        390,
        match port_index {
            0 => 370,
            6 | 7 => 145,
            _ => 102,
        }
    ]);
    Ok(n)
}

/// 在副本中重定向现有边的源端，目标、边 ID、分线点和未知字段均保留。
/// 首个接线输出复用原 ID，其余用图自身的编号分配器。最后校验整图再创建标签。
fn convert(e: &Editor, a: &App, draft: &Draft) -> Result<V> {
    validate(e, a)?;
    let values = draft.values()?;
    let mut doc = a.doc.clone();
    let id = key(&e.original["id"]);
    let [mut x, mut y] = pair(&e.original["pos"]);
    // 把生成的节点排在其它节点左侧，不移动下游和分组。
    for (i, n) in list(&doc["nodes"]).iter().enumerate() {
        if i != e.idx {
            x = x.min(crate::canvas::bounds(n).left() - 450.);
        }
    }
    let mut first = true;
    let mut ids = [const { None }; 8];
    for (i, link) in list(&e.original["outputs"]).iter().enumerate() {
        if !draft.connected[i] {
            continue;
        }
        let mut next = primitive(&a.catalog, i, &values[i], [x, y])?;
        y += num(&next["size"][1]) + 65.;
        next["outputs"][0]["links"] = link["links"].clone();
        let at = if first {
            first = false;
            next["id"] = e.original["id"].clone();
            next["order"] = e.original["order"].clone();
            doc["nodes"][e.idx] = next;
            e.idx
        } else {
            insert(&mut doc, next)?
        };
        ids[i] = Some(doc["nodes"][at]["id"].clone());
    }
    for l in doc["links"].as_array_mut().context("缺少边表")? {
        if key(slot(l, 1)) == id {
            let index = port(l, 2)?;
            let source = ids
                .get(index)
                .and_then(Option::as_ref)
                .context("缺少分镜输出")?;
            ensure!(
                compatible(PORTS[index].1, text(slot(l, 5))),
                "输出连线类型不匹配"
            );
            set_slot(l, 1, source.clone());
            set_slot(l, 2, json!(0));
        }
    }
    verify_links(&doc)?;
    prompt::compile(&doc, &a.catalog).map_err(|err| anyhow::anyhow!("副本编译未通过 · {err}"))?;
    Ok(doc)
}

pub(super) fn create_tab(e: &Editor, a: &mut App) -> Result<()> {
    let next = convert(e, a, e.portable.as_ref().context("请先预览原生副本")?)?;
    a.add_document(next, None);
    a.saved = V::Null;
    a.dirty = Some(true);
    a.status = "已创建分镜副本 · 请核对固定参数和提示词，另存或手动运行".into();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::story::tests::click;
    const DEMO: &str = include_str!("../../../examples/storyboard-copy.json");
    const BASE: &str = "http://127.0.0.1:18189";

    fn sample() -> Result<App> {
        let mut a = App::new(parse(DEMO)?, None, String::new());
        a.inspect_node("1")?;
        Ok(a)
    }
    #[test]
    fn portable_story_controls() {
        for policy in ["randomize", "fixed", "increment", "decrement"] {
            let meta = json!({"input":{"required":{"value":["INT",{"control_after_generate":policy}]}},"output":["INT"]});
            let n = prompt::create("PrimitiveInt", &meta, [0., 0.]);
            assert_eq!(n["widgets_values"], json!([0, policy]));
            assert_eq!(
                prompt::names(&n, &meta),
                ["value", "control_after_generate"]
            );
        }
    }

    #[test]
    fn portable_story_validation() -> Result<()> {
        let mut a = sample()?;
        let e = Editor::new(&a, 0)?;
        let mut d = Draft::new(&e, &a)?;
        let v = d.values()?;
        assert_eq!(
            &v[1..6],
            &[json!(128), json!(64), json!(42), json!(24), json!(4.5)]
        );
        assert!(d.prompt.contains("阿澄: “今天有一封寄给整条街的信。”"));
        assert!(d.prompt.contains("Characters: 阿澄, 阿榛"));
        assert_eq!(d.prompt.matches("一名穿芥黄色").count(), 1);
        let old = a.doc.clone();
        assert!(convert(&e, &a, &d).is_err());
        assert_eq!(old, a.doc);
        d.numbers[2] = "9007199254740993".into();
        assert!(d.values().is_err());
        d.numbers[2] = "99".into();
        d.connected[7] = true;
        assert!(d.values().is_err());
        d.negative = "synthetic".into();
        assert_eq!(d.values()?[7], "synthetic");
        d.numbers[4] = "NaN".into();
        assert!(d.values().is_err());
        for (path, value) in [
            ("/inputs/2/link", json!(123)),
            ("/outputs/3/name", json!("OTHER")),
            ("/widgets_values_named/seed_override", json!(12)),
            ("/mode", json!(2)),
        ] {
            a.doc = old.clone();
            *a.doc["nodes"][0].pointer_mut(path).unwrap() = value;
            assert!(Draft::new(&Editor::new(&a, 0)?, &a).is_err());
        }
        a.doc = old;
        let mut dirty = Editor::new(&a, 0)?;
        dirty.order.swap(0, 1);
        assert!(Draft::new(&dirty, &a).is_err());
        a.doc["nodes"][0]["pos"][0] = json!(999);
        assert!(Draft::new(&e, &a).is_err());
        Ok(())
    }

    /// 只读取真实文档，在本地副本验证整图，不打印正文、路径或任何工作流参数。
    #[test]
    fn portable_story_local() -> Result<()> {
        let Some(folder) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
            return Ok(());
        };
        if std::env::var("BETTER_CUI_TEST_SERVER").as_deref() != Ok(BASE) {
            return Ok(());
        }
        let cat = backend::catalog(BASE)?;
        let mut cases = 0;
        for entry in std::fs::read_dir(folder)? {
            let path = entry?.path();
            if !path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let doc = load(&path)?;
            for (idx, node) in list(&doc["nodes"])
                .iter()
                .enumerate()
                .filter(|(_, n)| local(n))
            {
                let mut a = App::new(doc.clone(), None, String::new());
                a.catalog = cat.clone();
                let e = Editor::new(&a, idx)?;
                let d = Draft::new(&e, &a)?;
                let values = d.values()?;
                ensure!(
                    prompt::compile(&doc, &cat).is_err(),
                    "需要缺少分镜插件的隔离目录"
                );
                let next = convert(&e, &a, &d)?;
                let api = prompt::compile(&parse(&next.to_string())?, &cat)?;
                ensure!(
                    list(&next["links"]).len() == list(&doc["links"]).len(),
                    "接线数变化"
                );
                for (l, after) in list(&doc["links"]).iter().zip(list(&next["links"])) {
                    if key(slot(l, 1)) == key(&node["id"]) {
                        let output = port(l, 2)?;
                        ensure!(
                            slot(after, 2) == 0
                                && api[key(slot(after, 1))]["inputs"]["value"] == values[output],
                            "输出未匹配"
                        );
                        ensure!(
                            [0, 3, 4, 5].iter().all(|&j| slot(l, j) == slot(after, j)),
                            "目标已变化"
                        );
                    } else {
                        ensure!(l == after, "无关边已变化");
                    }
                }
                ensure!(doc == a.doc && doc == load(&path)?, "原图发生变化");
                cases += 1;
            }
        }
        println!(
            "portable_story_local converted={cases} compiled={cases} submitted=0 files_written=0"
        );
        Ok(())
    }

    /// 仅有内置合成图可进入执行路径。所有下游都是核心节点，无模型和外部路径。
    #[test]
    #[ignore = "仅显式连接本机专用 CPU 服务"]
    fn portable_story_run() -> Result<()> {
        ensure!(
            std::env::var("BETTER_CUI_TEST_SERVER").as_deref() == Ok(BASE),
            "需要隔离服务"
        );
        let mut a = sample()?;
        a.catalog = backend::catalog(BASE)?;
        ensure!(
            a.catalog[crate::board::CLASS]["python_module"] == "custom_nodes.better_board_fixture",
            "需要合成测试环境"
        );
        let original = a.doc.clone();
        let ctx = egui::Context::default();
        click(&ctx, &mut a, "打开分镜编辑", 900.);
        click(&ctx, &mut a, "预览原生副本", 0.);
        let v = a
            .story
            .as_ref()
            .unwrap()
            .portable
            .as_ref()
            .context("未打开预览")?
            .values()?;
        if let Some(path) = std::env::var_os("BETTER_CUI_STORY_PREVIEW") {
            let path = PathBuf::from(path);
            ensure!(!path.exists(), "截图已存在");
            let mut cpu = crate::native::Cpu::new();
            #[cfg(all(windows, feature = "metrics"))]
            let mut meter = crate::metrics::Meter::new()?;
            for i in 0..10 {
                cpu.snapshot(&mut a, (i == 9).then_some(path.as_path()))?;
                #[cfg(all(windows, feature = "metrics"))]
                meter.sample()?;
            }
            #[cfg(all(windows, feature = "metrics"))]
            meter.report()?;
        }
        click(&ctx, &mut a, "在新标签创建副本", 0.);
        ensure!(a.story.is_none(), "{}", a.story.as_ref().unwrap().error);
        assert!(a.path.is_none() && a.saved.is_null() && a.dirty == Some(true));
        let copy = parse(&a.doc.to_string())?;
        let api = prompt::compile(&copy, &a.catalog)?;
        let mut advance = copy.clone();
        assert!(!prompt::next_seeds(&mut advance, &a.catalog));
        for n in list(&copy["nodes"])
            .iter()
            .filter(|n| n["type"] == "PrimitiveInt")
        {
            assert_eq!(n["widgets_values"][1], "fixed");
        }
        verify_links(&copy)?;
        assert!(
            list(&copy["nodes"])
                .iter()
                .all(|n| n["type"] != crate::multiline::JSON_PAGE)
        );
        a.activate(0)?;
        assert_eq!(a.doc, original);
        if let Some(path) = std::env::var_os("BETTER_CUI_STORY_COPY") {
            crate::graph::write_new_json(&PathBuf::from(path), &copy)?;
        }
        let mut texts = BTreeMap::new();
        let mut size = None;
        backend::execute(BASE, &copy, &api, |ev| match ev {
            Event::Text(id, s) => {
                texts.insert(id, s);
            }
            Event::Output(_, img, _, _) => {
                size = Some(img.resolution());
            }
            _ => {}
        })?;
        assert_eq!(size, Some([128, 64]));
        for (i, k) in [0, 3, 4, 5, 6].into_iter().enumerate() {
            let expected = v[k]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v[k].to_string());
            assert_eq!(texts.get(&(i + 2).to_string()), Some(&expected));
        }
        println!("portable_story_run outputs=7 text=5 size=128x64 original=unchanged restored=ok");
        Ok(())
    }
}
