//! 从当前时间线草稿生成独立的标准 MMAudio 试听图。源节点可能是未安装的定制版，
//! 所以只借用已识别的正文、固定参数和输入来源，不注册替代类、不复用原片混流输出。
use super::*;
use crate::mmaudio::SAMPLER;

const MAX_PARTS: usize = 128;

#[derive(Clone, Debug, PartialEq)]
struct Part {
    cue: usize,
    start: usize,
    count: usize,
}

pub(super) struct Draft {
    rate: String,
    single: bool,
    split: bool,
    increment: bool,
    suggested: Option<f64>,
    error: Option<String>,
}

/// 取帧使用绝对端点的同一种舍入方式。相邻段共享边界，不能分别舍入时长后累加。
/// 长段按帧数平分，避免 8.01 秒分出一个几乎没有内容的尾段。
fn parts(rows: &[Cue], one: Option<usize>, rate: f64, split: bool) -> Result<Vec<Part>> {
    ensure!(
        rate.is_finite() && rate > 0. && rate <= 1000.,
        "请填写有效的载入帧率"
    );
    let mut result = Vec::new();
    let mut last = 0.;
    for (i, row) in rows.iter().enumerate() {
        if one.is_some_and(|pick| pick != i) {
            continue;
        }
        let [a, b] = row.times;
        ensure!(
            a >= 0. && b > a && b <= MAX_SECONDS,
            "第 {} 段时间无效",
            i + 1
        );
        ensure!(
            one.is_some() || (a - last).abs() < 1e-8,
            "第 {} 段起点不连续。请从 0 秒连续排布，或仅试听选中段。",
            i + 1
        );
        ensure!(!row.body.trim().is_empty(), "第 {} 段没有提示词", i + 1);
        last = b;
        let left = (a * rate).round() as usize;
        let end = (b * rate).round() as usize;
        ensure!(end > left, "第 {} 段不足一帧", i + 1);
        let frames = end - left;
        let max = if split {
            ((8. * rate).floor() as usize).clamp(1, 4096)
        } else {
            4096
        };
        let n = frames.div_ceil(max);
        ensure!(
            result.len() + n <= MAX_PARTS,
            "分块超过 {MAX_PARTS} 个，请缩短时段或选择单段"
        );
        for j in 0..n {
            let start = left + frames * j / n;
            let count = left + frames * (j + 1) / n - start;
            result.push(Part {
                cue: i,
                start,
                count,
            });
        }
    }
    ensure!(!result.is_empty(), "没有可试听的时段");
    Ok(result)
}

fn input<'a>(node: &'a V, name: &str) -> Result<&'a V> {
    list(&node["inputs"])
        .iter()
        .find(|p| p["name"] == name)
        .map(|p| &p["link"])
        .filter(|id| !id.is_null())
        .with_context(|| format!("请先连接 {name} 输入"))
}

fn upstream<'a>(
    resolver: &prompt::InputResolver<'a>,
    node: &V,
    name: &str,
) -> Result<(&'a V, usize)> {
    let source = resolver
        .upstream(&[], input(node, name)?)?
        .with_context(|| format!("没有找到 {name} 的来源"))?;
    ensure!(source.path.is_empty(), "暂不展开子图内的 {name} 来源");
    Ok((source.node, source.port))
}

/// 仅当帧率线和图片线回到同一台 VHS 加载器才采用强制帧率。原片自动帧率、
/// 已接线的速率、额外抽帧和损坏的本地 fps 槽都不应凭默认值推断。
fn rate_hint(e: &Editor, app: &App) -> Option<f64> {
    let n = &e.before;
    let rate = if input(n, "fps").is_ok() {
        let (resolver, _) =
            prompt::input_origins(&app.doc, &app.catalog, loop_video::TIMELINE, "fps").ok()?;
        let (info, 0) = upstream(&resolver, n, "fps").ok()? else {
            return None;
        };
        let (video, 3) = upstream(&resolver, info, "video_info").ok()? else {
            return None;
        };
        let (images, 0) = upstream(&resolver, n, "images").ok()? else {
            return None;
        };
        let v = &video["widgets_values"];
        if info["type"] != "VHS_VideoInfoLoaded"
            || video["id"] != images["id"]
            || !matches!(text(&video["type"]), "VHS_LoadVideo" | "VHS_LoadVideoPath")
            || v["select_every_nth"] != 1
            || ["select_every_nth", "force_rate", "meta_batch"]
                .iter()
                .any(|k| input(video, k).is_ok())
        {
            return None;
        }
        v["force_rate"].as_f64()?
    } else {
        n["widgets_values"][0].as_f64()?
    };
    (rate > 0. && rate <= 1000.).then_some(rate)
}

/// 为新图重新分配编号并重建端口。只复制三路输入真正依赖的节点，不携带原图的
/// 无关保存、文件操作、提词便签或工作流 ID。命名引线和旁路用正式编译器解析。
struct CopyInputs<'a> {
    resolver: prompt::InputResolver<'a>,
    catalog: &'a V,
    done: BTreeMap<String, usize>,
    visiting: BTreeSet<String>,
    y: f32,
}

impl CopyInputs<'_> {
    fn copy(&mut self, doc: &mut V, node: &V, name: &str, depth: usize) -> Result<(usize, usize)> {
        let (source, port) = upstream(&self.resolver, node, name)?;
        let id = key(&source["id"]);
        if let Some(&at) = self.done.get(&id) {
            return Ok((at, port));
        }
        ensure!(
            depth < 24 && self.done.len() < 128 && self.visiting.insert(id.clone()),
            "上游过深、过大或存在循环"
        );
        let class = text(&source["type"]);
        let meta = &self.catalog[class];
        ensure!(
            meta.is_object()
                && meta["output_node"] != true
                && !prompt::virtual_node(class, self.catalog),
            "无法独立复制上游节点 {class}，请检查目录和输出副作用"
        );
        let mut node = source.clone();
        let mut edges = vec![];
        for (i, p) in list(&source["inputs"]).iter().enumerate() {
            if !p["link"].is_null() {
                edges.push((i, self.copy(doc, source, text(&p["name"]), depth + 1)?));
                node["inputs"][i]["link"] = V::Null;
            }
        }
        for i in 0..list(&source["outputs"]).len() {
            node["outputs"][i]["links"] = json!([]);
        }
        node["pos"] = json!([-(depth as f32) * 480., self.y]);
        self.y += crate::canvas::bounds(&node).height().max(110.) + 84.;
        let index = insert(doc, node)?;
        for (to, from) in edges {
            connect(doc, from, (index, to))?;
        }
        self.done.insert(id.clone(), index);
        self.visiting.remove(&id);
        Ok((index, port))
    }
}

/// 按目录里的名称绑定值和输入，允许控件重排，拒绝未知新增控件或类型改变。
/// 值越界时直接指出是哪一项，不能让原版重开时悄悄夹到另一帧。
fn add(
    doc: &mut V,
    cat: &V,
    class: &str,
    pos: [f32; 2],
    values: V,
    edges: &[(&str, (usize, usize))],
) -> Result<usize> {
    let m = &cat[class];
    ensure!(
        m.is_object() && (m["output_node"] == true) == (class == "PreviewAudio"),
        "缺少兼容的 {class} 节点，请加载对应后端目录"
    );
    if class != "PreviewAudio" {
        let kind = if class == "ImageFromBatch" {
            "IMAGE"
        } else {
            "AUDIO"
        };
        ensure!(
            m["output"] == json!([kind]) && m["output_is_list"][0] != true,
            "{class} 输出类型不一致"
        );
    }
    let mut n = prompt::create(class, m, pos);
    let fields = prompt::names(&n, m);
    ensure!(
        fields.len() == values.as_object().context("参数无效")?.len(),
        "{class} 控件版本不同"
    );
    for (i, k) in fields.iter().enumerate() {
        let value = values
            .get(k)
            .with_context(|| format!("未知控件 {class}.{k}"))?;
        let spec = prompt::spec(m, k);
        // 种子后面的策略控件由前端生成，在后端声明中没有单独的类型。
        let valid = match k.as_str() {
            "control_after_generate" => value == "fixed",
            "direction" => {
                let options = if spec[0] == "COMBO" {
                    &spec[1]["options"]
                } else {
                    &spec[0]
                };
                list(options).contains(value)
            }
            "prompt" | "negative_prompt" => spec[0] == "STRING" && value.is_string(),
            "mask_away_clip" | "force_offload" => spec[0] == "BOOLEAN" && value.is_boolean(),
            "duration" | "cfg" => spec[0] == "FLOAT" && value.is_number(),
            _ => spec[0] == "INT" && value.is_u64(),
        };
        ensure!(valid, "{class}.{k} 的类型或选项不兼容");
        if let Some(num) = value.as_f64() {
            ensure!(
                spec[1]["min"].as_f64().is_none_or(|v| num >= v)
                    && spec[1]["max"].as_f64().is_none_or(|v| num <= v),
                "{class}.{k} 超出节点允许范围"
            );
        }
        n["widgets_values"][i] = value.clone();
    }
    if class == SAMPLER {
        n["size"] = json!([385, 370]);
    }
    let index = insert(doc, n)?;
    for &(name, from) in edges {
        let kind = match name {
            "image" | "images" => "IMAGE",
            "mmaudio_model" => "MMAUDIO_MODEL",
            "feature_utils" => "MMAUDIO_FEATUREUTILS",
            _ => "AUDIO",
        };
        ensure!(
            prompt::spec(m, name)[0] == kind,
            "{class}.{name} 输入类型不一致"
        );
        let i = list(&doc["nodes"][index]["inputs"])
            .iter()
            .position(|p| p["name"] == name)
            .with_context(|| format!("缺少输入 {class}.{name}"))?;
        connect(doc, from, (index, i))?;
    }
    Ok(index)
}

fn convert(e: &Editor, app: &App, draft: &Draft) -> Result<V> {
    ensure!(
        e.current(app) && e.scope.is_none() && !app.busy,
        "请在根画布空闲时创建副本"
    );
    ensure!(
        e.ready() && !e.confirm_delete && e.drag.is_none(),
        "请先完成时段编辑"
    );
    let n = &e.before;
    ensure!(e.render()? == e.raw, "请先应用时段修改，再打开标准节点副本");
    ensure!(!matches!(n["mode"].as_i64(), Some(2 | 4)), "请先启用时间线");
    for p in list(&n["inputs"]) {
        ensure!(
            p["link"].is_null()
                || matches!(
                    text(&p["name"]),
                    "mmaudio_model" | "feature_utils" | "images" | "fps"
                ),
            "输入 {} 已接线，不能改用本地值",
            text(&p["name"])
        );
    }
    let v = &n["widgets_values"];
    for (i, k) in [(1, "timeline"), (2, "seed"), (4, "steps"), (5, "cfg")] {
        ensure!(
            n["widgets_values_named"].get(k).is_none_or(|x| *x == v[i]),
            "请先核对 {k} 的具名值"
        );
    }
    let rate = draft.fps()?;
    let seed = v[2].as_u64().context("种子无效")?;
    let chunks = parts(&e.rows, draft.single.then_some(e.active), rate, draft.split)?;
    let (resolver, _) =
        prompt::input_origins(&app.doc, &app.catalog, loop_video::TIMELINE, "images")?;
    let mut doc = empty_workflow();
    let mut inputs = CopyInputs {
        resolver,
        catalog: &app.catalog,
        done: Default::default(),
        visiting: Default::default(),
        y: 0.,
    };
    let model = inputs.copy(&mut doc, n, "mmaudio_model", 0)?;
    let features = inputs.copy(&mut doc, n, "feature_utils", 0)?;
    let images = inputs.copy(&mut doc, n, "images", 0)?;
    let mut audio = None;
    for (j, part) in chunks.iter().enumerate() {
        let y = j as f32 * 460.;
        let idx = add(
            &mut doc,
            &app.catalog,
            "ImageFromBatch",
            [590., y],
            json!({"batch_index":part.start,"length":part.count}),
            &[("image", images)],
        )?;
        let fixed = if draft.increment {
            seed.checked_add(j as u64).context("递增种子溢出")?
        } else {
            seed
        };
        let sampler = add(
            &mut doc,
            &app.catalog,
            SAMPLER,
            [1000., y],
            json!({"duration":part.count as f64/rate,"steps":v[4],"cfg":v[5],"seed":fixed,
            "control_after_generate":"fixed","prompt":e.rows[part.cue].body,
            "negative_prompt":"","mask_away_clip":false,"force_offload":true}),
            &[
                ("mmaudio_model", model),
                ("feature_utils", features),
                ("images", (idx, 0)),
            ],
        )?;
        doc["nodes"][sampler]["title"] = json!(format!(
            "第 {} 段 · 帧 {}–{}",
            part.cue + 1,
            part.start,
            part.start + part.count - 1
        ));
        audio = Some(match audio {
            None => sampler,
            Some(prev) => add(
                &mut doc,
                &app.catalog,
                "AudioConcat",
                [1480., y],
                json!({"direction":"after"}),
                &[("audio1", (prev, 0)), ("audio2", (sampler, 0))],
            )?,
        });
    }
    let end = add(
        &mut doc,
        &app.catalog,
        "PreviewAudio",
        [1900., (chunks.len() - 1) as f32 * 460.],
        json!({}),
        &[("audio", (audio.context("缺少音频")?, 0))],
    )?;
    verify_links(&doc)?;
    let api = prompt::compile(&doc, &app.catalog)?;
    ensure!(
        prompt::output_count(&api, &app.catalog) == 1
            && api[key(&doc["nodes"][end]["id"])]["class_type"] == "PreviewAudio",
        "副本应只有音频预览输出"
    );
    Ok(doc)
}

impl Draft {
    pub(super) fn new(e: &Editor, app: &App) -> Self {
        let suggested = rate_hint(e, app);
        Self {
            rate: suggested.map(|n| n.to_string()).unwrap_or_default(),
            single: false,
            split: true,
            increment: true,
            suggested,
            error: None,
        }
    }
    fn fps(&self) -> Result<f64> {
        self.rate.trim().parse().context("请填写实际载入的每秒帧数")
    }

    fn body(&mut self, ui: &mut Ui, e: &Editor) {
        ui.heading("标准 MMAudio 试听副本");
        ui.weak(
            "新标签只包含所需的上游、分段取帧、音频采样、顺序拼接和试听。不会保存文件或提交任务。",
        );
        ui.add_space(5.);
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.single, false, "全部连续时段");
            ui.selectable_value(&mut self.single, true, format!("仅第 {} 段", e.active + 1));
            ui.separator();
            ui.label("帧率");
            ui.add(
                egui::TextEdit::singleline(&mut self.rate)
                    .desired_width(70.)
                    .hint_text("fps"),
            );
            ui.weak(if self.suggested.is_some() {
                "来自保存的设置，请核对"
            } else {
                "无法从上游确定，请填写"
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.split, "长段均分为最多 8 秒的块");
            ui.checkbox(&mut self.increment, "每块种子加 1");
        });
        let v = &e.before["widgets_values"];
        ui.label(format!(
            "起始种子 {}    步数 {}    CFG {}    固定种子策略    负面提示词为空",
            v[2], v[4], v[5]
        ));
        ui.separator();
        let plan = self
            .fps()
            .and_then(|rate| parts(&e.rows, self.single.then_some(e.active), rate, self.split));
        match plan {
            Err(err) => {
                ui.colored_label(C::LIGHT_YELLOW, err.to_string());
            }
            Ok(plan) => {
                let count: usize = plan.iter().map(|p| p.count).sum();
                ui.label(format!(
                    "{} 个采样器    {} 帧    预计 {:.3} 秒",
                    plan.len(),
                    count,
                    count as f64 / self.fps().unwrap()
                ));
                for (i, part) in plan.iter().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            C::LIGHT_BLUE,
                            format!("{:02}   第 {} 段", i + 1, part.cue + 1),
                        );
                        ui.monospace(format!(
                            "{} – {}    {} 帧",
                            part.start,
                            part.start + part.count - 1,
                            part.count
                        ));
                    });
                    let body = &e.rows[part.cue].body;
                    ui.add(egui::Label::new(body.as_str()).truncate())
                        .on_hover_text(body);
                }
            }
        }
        ui.separator();
        if loop_video::invalid(&e.before) {
            ui.colored_label(
                C::LIGHT_YELLOW,
                "源节点含无效的备用帧率或生成策略。只使用现稿，旧稿仍在原标签。",
            );
        }
        ui.weak("请检查源视频长度。每块独立生成，按帧率取整。未启用画面遮蔽，启用采样后卸载。");
        ui.weak("不含定制节点的淡入淡出、上下文、时段报告或原片混流，接缝与成品时长可能不同。");
        ui.weak("运行后可在音频查看器里点「音视频混流」，选择从同一时刻开始的本地视频。");
    }

    pub(super) fn window(mut self, ctx: &egui::Context, mut e: Editor, app: &mut App) {
        let mut back = false;
        let mut create = false;
        let modal = egui::Modal::new(egui::Id::unique("mmaudio-standard")).show(ctx, |ui| {
            let size = ctx.content_rect().size();
            ui.set_width((size.x - 80.).clamp(280., 720.));
            egui::ScrollArea::vertical()
                .max_height((size.y - 156.).max(110.))
                .show(ui, |ui| self.body(ui, &e));
            if let Some(message) = &self.error {
                ui.colored_label(C::LIGHT_RED, message);
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                back = ui.button("返回时段").clicked();
                create = ui
                    .add(Button::new("在新标签创建试听副本").fill(C::from_rgb(46, 90, 175)))
                    .clicked();
            });
        });
        if create {
            match convert(&e, app, &self) {
                Ok(doc) => {
                    app.add_document(doc, None);
                    app.saved = V::Null;
                    app.dirty = Some(true);
                    app.status = "已创建音频试听副本 · 请检查模型、帧率与时长后手动运行".into();
                    return;
                }
                Err(err) => self.error = Some(format!("{err:#}")),
            }
        }
        if !back && !modal.should_close() {
            e.portable = Some(self);
        }
        app.timing = Some(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{gesture, text_control, tick};
    use std::path::Path;

    #[test]
    fn standard_timing_frames_and_selection() -> Result<()> {
        let rows = parse_rows("0-8.01: 雨\n8.01-10: 风")?;
        let list = parts(&rows, None, 25., true)?;
        assert_eq!(list.iter().map(|p| p.count).collect::<Vec<_>>(), [200, 50]);
        let list = parts(&rows, None, 30., true)?;
        assert_eq!(list.last().unwrap().start + list.last().unwrap().count, 300);
        let rows = parse_rows("0-8.03: 雨\n8.03-10: 风")?;
        let list = parts(&rows, None, 30., true)?;
        assert_eq!(
            list.iter().map(|p| p.count).collect::<Vec<_>>(),
            [120, 121, 59]
        );
        let rows = parse_rows("0-1: A\n0.9-2: B\n2.5-4: C")?;
        assert!(parts(&rows, None, 24., true).is_err());
        assert_eq!(
            parts(&rows, Some(2), 24., true)?,
            [Part {
                cue: 2,
                start: 60,
                count: 36
            }]
        );
        for (s, fps) in [
            ("0-0.01: A", 24.),
            ("0-2: A", 0.),
            ("0-2: A", f64::NAN),
            ("0-2: ", 25.),
            ("0-9999: A", 30.),
        ] {
            assert!(parts(&parse_rows(s)?, None, fps, true).is_err());
        }
        Ok(())
    }

    fn catalog() -> Result<V> {
        Ok(serde_json::from_slice(&std::fs::read(
            std::env::var_os("BETTER_CUI_BRANCH_CATALOG").context("缺少目录")?,
        )?)?)
    }
    fn sample() -> Result<App> {
        let mut a = App::new(
            parse(include_str!("../../../examples/audio-standard.json"))?,
            None,
            String::new(),
        );
        a.catalog = catalog()?;
        a.inspect_node("5")?;
        a.open_timing()?;
        Ok(a)
    }

    #[test]
    #[ignore = "隔离目录和原版回读测试"]
    fn standard_timing_copy_ui() -> Result<()> {
        let mut a = sample()?;
        let original = a.doc.clone();
        let ctx = egui::Context::default();
        for label in ["标准节点副本", "在新标签创建试听副本"] {
            for _ in 0..5 {
                tick(&ctx, &mut a, vec![]);
            }
            let pos = text_control(&ctx, &mut a, label, 0.);
            gesture(&ctx, &mut a, pos, pos);
        }
        if let Some(editor) = &a.timing {
            anyhow::bail!(
                "未创建副本 {:?} {:?}",
                editor.error,
                editor.portable.as_ref().map(|v| &v.error)
            );
        }
        ensure!(
            a.tab_count() == 2 && a.path.is_none() && a.serial == 0 && a.dirty == Some(true),
            "标签状态不符"
        );
        let api = prompt::compile(&a.doc, &a.catalog)?;
        let nodes = api.as_object().unwrap();
        let class = |c: &str| nodes.values().filter(|n| n["class_type"] == c).count();
        ensure!(
            class(SAMPLER) == 3
                && class("ImageFromBatch") == 3
                && class("AudioConcat") == 2
                && class("PreviewAudio") == 1
                && class(loop_video::TIMELINE) == 0,
            "标准节点数目错误"
        );
        if let Some(folder) = std::env::var_os("BETTER_CUI_STANDARD_EXAMPLE") {
            // 只输出内置合成样例。真实工作流的检查不经过该入口。
            std::fs::write(
                Path::new(&folder).join("standard.json"),
                serde_json::to_vec(&a.doc)?,
            )?;
        }
        a.activate(0)?;
        ensure!(
            a.doc == original && a.undo.is_empty() && a.serial == 0,
            "原标签发生变化"
        );
        println!(
            "standard_timing_ui nodes={} source=unchanged preview=1 submitted=0",
            nodes.len()
        );
        Ok(())
    }

    #[test]
    #[ignore = "用户原图仅在内存中转换和编译"]
    fn standard_timing_private() -> Result<()> {
        let root = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS").context("需要本机工作流目录")?;
        let mut matched = 0;
        for item in std::fs::read_dir(root)? {
            let path = item?.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let doc = load(&path)?;
            let Some(index) = list(&doc["nodes"]).iter().position(loop_video::timeline) else {
                continue;
            };
            let mut app = App::new(doc.clone(), Some(path.clone()), String::new());
            app.catalog = catalog()?;
            ensure!(
                prompt::compile(&doc, &app.catalog).is_err(),
                "原图已有配套目录，请改用原版测试"
            );
            let editor = Editor::new(&app, index)?;
            let mut draft = Draft::new(&editor, &app);
            ensure!(
                draft.suggested == Some(25.) && editor.rows.len() == 5,
                "自动推断的帧率或段数不符"
            );
            for single in [false, true] {
                draft.single = single;
                let out = convert(&editor, &app, &draft)?;
                let api = prompt::compile(&out, &app.catalog)?;
                let nodes = api.as_object().unwrap();
                let mut spans = vec![];
                for s in nodes.values().filter(|n| n["class_type"] == SAMPLER) {
                    let frame = &nodes[text(&s["inputs"]["images"][0])];
                    let images = &frame["inputs"]["image"];
                    ensure!(
                        frame["class_type"] == "ImageFromBatch"
                            && nodes[text(&images[0])]["class_type"] == "VHS_LoadVideo",
                        "旁路后的取帧来源不正确"
                    );
                    let start = frame["inputs"]["batch_index"].as_u64().unwrap();
                    let len = frame["inputs"]["length"].as_u64().unwrap();
                    let cue = editor
                        .rows
                        .iter()
                        .find(|r| {
                            (r.times[0] * 25.).round() <= start as f64
                                && (r.times[1] * 25.).round() > start as f64
                        })
                        .unwrap();
                    ensure!(
                        s["inputs"]["prompt"] == cue.body
                            && s["inputs"]["duration"].as_f64() == Some(len as f64 / 25.),
                        "提示词或时长有误"
                    );
                    spans.push((start, len));
                }
                spans.sort_unstable();
                let mut frames = 0;
                for &(start, len) in &spans {
                    ensure!(start == frames && (1..=200).contains(&len), "分段不连续");
                    frames += len;
                }
                ensure!(frames == if single { 300 } else { 1500 }, "帧数不符");
                println!(
                    "standard_timing_private single={single} cues={} samplers={} frames={frames} compiled=true submitted=0",
                    editor.rows.len(),
                    spans.len()
                );
            }
            ensure!(
                app.doc == doc && app.serial == 0 && app.path == Some(path),
                "原文档发生变化"
            );
            matched += 1;
        }
        ensure!(matched > 0, "实际工作流中未找到定制时间线");
        Ok(())
    }

    #[test]
    #[ignore = "需要标准 MMAudio 声明"]
    fn standard_timing_reject_mismatch() -> Result<()> {
        let mut a = sample()?;
        let e = a.timing.take().unwrap();
        let mut d = Draft::new(&e, &a);
        let before = a.doc.clone();
        d.rate = "NaN".into();
        assert!(convert(&e, &a, &d).is_err());
        d.rate = "4".into();
        a.catalog["ImageFromBatch"]["input"]["required"]["length"][1]["max"] = json!(3);
        assert!(convert(&e, &a, &d).is_err());
        a.catalog = catalog()?;
        a.catalog["MMAudioSampler"]["input"]["required"]["cfg"][0] = json!("INT");
        assert!(convert(&e, &a, &d).is_err());
        a.catalog = catalog()?;
        a.catalog["AudioConcat"]["input"]["required"]["direction"] = json!([["before"]]);
        assert!(convert(&e, &a, &d).is_err());
        a.catalog = catalog()?;
        a.catalog["AudioConcat"] = V::Null;
        assert!(convert(&e, &a, &d).is_err());
        assert!(before == a.doc && a.tab_count() == 1 && a.serial == 0);
        Ok(())
    }
}
