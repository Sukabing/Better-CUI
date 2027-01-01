//! H3 拼接的独立工作流。只从完成的历史记录中取后端相对文件名，
//! 不把任务顺序、导演报告或 VHS 的中间产物列表当作用户的剪辑顺序。
use super::*;
use crate::h3::MANIFEST;

const LIMIT: usize = 64;
const MAX_JSON: usize = 256 * 1024;
const CATEGORY: &str = "Better-CUI/compat";

/// 保留路径的实际拼写。禁止盘符和跳出后端输出根目录，且不解析 URL、日期
/// 占位符或本地文件系统。后端仍需在真正打开媒体文件时复查路径与链接。
fn relative_path(value: &str, ext: &str) -> Result<String> {
    let path = value.replace('\\', "/");
    ensure!(
        path.rsplit('/')
            .next()
            .and_then(|name| name.rsplit_once('.'))
            .is_some_and(|(base, suffix)| !base.is_empty() && suffix.eq_ignore_ascii_case(ext)),
        "请选择 .{ext} 文件"
    );
    for part in path.split('/') {
        ensure!(
            !part.is_empty()
                && !part.ends_with([' ', '.'])
                && !part.contains([':', '"', '<', '>', '|', '?', '*'])
                && !part.chars().any(char::is_control),
            "请填写后端输出目录内的相对路径"
        );
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        ensure!(
            !matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            ) && !["COM", "LPT"]
                .iter()
                .any(|prefix| stem.strip_prefix(prefix).is_some_and(|n| matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                ))),
            "文件路径包含设备名"
        );
    }
    Ok(path)
}

fn clip_path(value: &str) -> Result<String> {
    relative_path(value, "mp4")
}

/// 用具名结构拒绝重复的 segments 键，避免普通 JSON 映射静默保留最后一份列表。
/// 与后端一样按原文限制字节数。动态接线的值在运行时才可得，不检查本地文件系统。
fn check_inline(raw: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Clips {
        segments: Vec<String>,
    }
    ensure!(raw.len() <= MAX_JSON, "清单超过 256 KiB");
    ensure!(raw.trim_start().starts_with('{'), "清单需要 JSON 对象");
    let clips: Clips = serde_json::from_str(raw).context("清单只支持一个 segments 字符串数组")?;
    ensure!(
        (1..=LIMIT).contains(&clips.segments.len()),
        "需要 1 至 {LIMIT} 个片段"
    );
    for name in clips.segments {
        clip_path(&name)?;
    }
    Ok(())
}

/// 清单允许刻意重复使用同一镜头；仅候选区去重。长度按实际序列化后的 UTF-8
/// 字节数判断，避免将多字节文件名或 JSON 转义后过长的结果送入队列。
fn manifest(paths: &[String]) -> Result<String> {
    ensure!(
        (1..=LIMIT).contains(&paths.len()),
        "需要 1 至 {LIMIT} 个片段"
    );
    let paths = paths
        .iter()
        .map(|s| clip_path(s))
        .collect::<Result<Vec<_>>>()?;
    let value = serde_json::to_string(&json!({"segments": paths}))?;
    ensure!(value.len() <= MAX_JSON, "清单超过 256 KiB");
    Ok(value)
}

fn available(catalog: &V) -> bool {
    let meta = &catalog[MANIFEST];
    meta["category"] == CATEGORY && meta["output_node"] == true
}

/// 只新建一个已校验的兼容输出节点。不能克隆原图再断开 after，否则其余
/// SaveImage、VideoCombine 依然是活跃的输出节点，整图运行会重新推理。
pub(crate) fn build(paths: &[String], catalog: &V) -> Result<V> {
    ensure!(
        available(catalog),
        "需要安装 Better-CUI 兼容拼接节点并刷新目录"
    );
    let meta = &catalog[MANIFEST];
    let mut node = prompt::create(MANIFEST, meta, [80., 100.]);
    ensure!(
        crate::saved_widgets::conflict(&node, meta).is_none(),
        "拼接控件与当前版本不匹配"
    );
    let keys = prompt::names(&node, meta);
    let raw = manifest(paths)?;
    for (key, value) in [
        ("manifest_json", json!(raw)),
        ("manifest_path", json!("")),
        ("segment_dir", json!("")),
        ("output_dir", json!("joined")),
        ("filename", json!("concat_%Y%m%d_%H%M%S")),
        ("delete_sources", json!(false)),
        ("verify", json!(true)),
        ("skip_signature_check", json!(false)),
    ] {
        let i = keys.iter().position(|k| k == key).context("缺少拼接控件")?;
        node["widgets_values"][i] = value;
    }
    node["size"] = json!([440, 460]);
    prompt::sync_named(&mut node, meta);
    let mut doc = empty_workflow();
    insert(&mut doc, node)?;
    let api = prompt::compile(&doc, catalog)?;
    ensure!(
        api.as_object().is_some_and(|map| map.len() == 1)
            && api["1"]["inputs"]["manifest_json"] == raw
            && api["1"]["inputs"]["after"].is_null(),
        "拼接图包含非预期的依赖项"
    );
    Ok(doc)
}

/// 只检查实际提交的执行图。旧文件和 API 导出仍能完整保存，选中其他
/// 输出单独运行也不受影响。导演只有在分段导出模式下才会逐段报告 MP4。
pub(super) fn before_submit(api: &V, catalog: &V) -> Result<()> {
    if !available(catalog) {
        return Ok(());
    }
    for (id, node) in api.as_object().into_iter().flatten() {
        if node["class_type"] != MANIFEST {
            continue;
        }
        let input = &node["inputs"];
        let path = &input["manifest_path"];
        let body = &input["manifest_json"];
        let path_text = text(path);
        let inline = text(body);
        ensure!(
            path_text.is_empty() || inline.is_empty(),
            "#{id} 请只填清单正文或清单路径中的一项"
        );
        if !path_text.is_empty() {
            relative_path(path_text, "json").with_context(|| format!("#{id} 清单路径无效"))?;
        }
        if !inline.is_empty() {
            check_inline(inline).with_context(|| format!("#{id} 清单正文无效"))?;
        }
        // 有明确清单时 after 仅代表依赖关系，任意上游端口均可用。
        if path.is_array() || body.is_array() || !path_text.is_empty() || !inline.is_empty() {
            continue;
        }
        let after = &input["after"];
        ensure!(
            !after.is_null(),
            "#{id} 未指定片段，请使用「按顺序拼接视频…」或提供清单"
        );
        let Some(source) = after.get(0).and_then(V::as_str) else {
            continue;
        };
        if api[source]["class_type"] == crate::vhs::COMBINE {
            ensure!(
                api[source]["inputs"]["save_output"] != false,
                "#{id} 请在 VHS 启用保存输出，临时视频不能自动拼接"
            );
        }
        if api[source]["class_type"] == crate::director::CLASS {
            ensure!(after[1] == 5, "#{id} 请连接导演的 report 输出");
            let track = &api[source]["inputs"]["timeline_data"];
            // 上游端口连接的运行值未知，由后端根据本次报告做最终检查。
            if track.is_array() {
                continue;
            }
            let data: V = serde_json::from_str(text(track)).context("请先核对导演时间线")?;
            ensure!(
                crate::director::exports_segments(&data),
                "#{id} 请在导演台选择「分段导出」，或提供明确清单。已有成片可用「按顺序拼接视频…」。"
            );
            ensure!(
                !["runSelectEnabled", "run_select_enabled"]
                    .iter()
                    .any(|k| data[*k] == true),
                "#{id} 自动拼接需要完整分段，请关闭「选择运行」，或单独运行视频分支"
            );
        }
    }
    Ok(())
}

/// /history 按写入时间升序，最新的任务先显示。只提取已完成的输出文件，
/// 不使用 preview、fullpath 或文件夹扫描；任务历史可能同时包含封面和临时视频。
fn candidates(history: &V) -> Result<Vec<String>> {
    let rows = history.as_object().context("后端历史格式无效")?;
    let mut result = vec![];
    let mut seen = BTreeSet::new();
    for entry in rows.values().rev() {
        if entry["status"]["status_str"] != "success" || entry["status"]["completed"] != true {
            continue;
        }
        for node in entry["outputs"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(_, n)| n)
        {
            for key in ["gifs", "images", "videos"] {
                for item in list(&node[key]) {
                    if item["type"] != "output" {
                        continue;
                    }
                    let Some(name) = item["filename"].as_str() else {
                        continue;
                    };
                    if name.contains(['/', '\\']) {
                        continue;
                    }
                    let folder = match item.get("subfolder") {
                        None => "",
                        Some(v) => {
                            let Some(path) = v.as_str() else { continue };
                            path
                        }
                    };
                    let p = if folder.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{folder}/{name}")
                    };
                    if p.len() <= 4096
                        && let Ok(path) = clip_path(&p)
                        && seen.insert(path.clone())
                    {
                        result.push(path);
                    }
                }
            }
        }
    }
    Ok(result)
}

#[derive(Default)]
pub(super) struct Dialog {
    paths: Vec<String>,
    typed: String,
    recent: Vec<String>,
    pending: Option<Receiver<Result<Vec<String>>>>,
    feedback: String,
}

impl Dialog {
    fn append(&mut self, raw: &str) -> Result<()> {
        let paths = raw
            .lines()
            .filter(|s| !s.is_empty())
            // 多读一项用于提示超限，避免对粘贴进来的任意长列表逐项分配。
            .take(LIMIT + 1)
            .map(clip_path)
            .collect::<Result<Vec<_>>>()?;
        ensure!(!paths.is_empty(), "请填写相对路径");
        let mut next = self.paths.clone();
        next.extend(paths);
        manifest(&next)?;
        self.paths = next;
        self.feedback.clear();
        Ok(())
    }

    fn refresh(&mut self, base: String) {
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.feedback.clear();
        // 只在显式点击后取历史。关闭或切换后端时丢弃接收端，过期回执
        // 无法进入新列表。后台不下载媒体、不缓存提示词或整份任务记录。
        std::thread::spawn(move || {
            let result = backend::get(&backend::http(), &format!("{base}/history?max_items=20"))
                .and_then(|history| candidates(&history));
            let _ = tx.send(result);
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Ok(Ok(paths)) => {
                self.feedback = format!("最近 20 项任务中可用的 MP4 · {}", paths.len());
                self.recent = paths;
            }
            Ok(Err(e)) => self.feedback = format!("读取历史失败 · {e:#}"),
            Err(mpsc::TryRecvError::Disconnected) => self.feedback = "读取历史中断".into(),
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(60));
                return;
            }
        }
        self.pending = None;
    }

    fn order(&mut self, ui: &mut Ui, height: f32) {
        let mut change = None;
        egui::ScrollArea::vertical()
            .id_salt("order")
            .max_height(height)
            .show(ui, |ui| {
                for (i, path) in self.paths.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.monospace(format!("{:02}", i + 1));
                        if ui.add_enabled(i > 0, Button::new("上移")).clicked() {
                            change = Some((i, i - 1));
                        }
                        if ui
                            .add_enabled(i + 1 < self.paths.len(), Button::new("下移"))
                            .clicked()
                        {
                            change = Some((i, i + 1));
                        }
                        if ui.button("移除").clicked() {
                            change = Some((i, i));
                        }
                        ui.add(egui::Label::new(path).truncate())
                            .on_hover_text(path);
                    });
                }
            });
        if let Some((i, j)) = change {
            if i == j {
                self.paths.remove(i);
            } else {
                self.paths.swap(i, j);
            }
            self.feedback.clear();
        }
    }
}

impl App {
    pub(super) fn segments_button(&mut self, ui: &mut Ui) {
        if ui
            .add_enabled(
                available(&self.catalog) && !self.working(),
                Button::new("按顺序拼接视频…"),
            )
            .on_hover_text("从后端输出选择 MP4，建立独立工作流，不重新运行生成分支")
            .on_disabled_hover_text("需要 Better-CUI 兼容拼接节点，且没有正在运行的任务")
            .clicked()
        {
            self.segments = Some(Dialog::default());
            ui.close();
        }
    }

    pub(super) fn segments_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.segments.take() else {
            return;
        };
        dialog.poll(ctx);
        let mut close = false;
        let height = (ctx.content_rect().height() * 0.18).clamp(60., 192.);
        let modal = egui::Modal::new(egui::Id::unique("segments")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.).clamp(310., 660.));
            ui.heading("按顺序拼接视频");
            ui.weak("只创建独立的拼接工作流。运行后成片写入后端输出目录 joined，保留所有源片段。");
            ui.separator();
            ui.horizontal(|ui| {
                let online = self.reconnect.is_none() && !self.base.is_empty();
                if ui
                    .add_enabled(
                        online && dialog.pending.is_none(),
                        Button::new("读取最近输出"),
                    )
                    .on_disabled_hover_text("请先连接后端并等待加载完成")
                    .clicked()
                {
                    dialog.refresh(self.base.clone());
                }
                if dialog.pending.is_some() {
                    ui.spinner();
                }
                ui.weak("点文件名按顺序加入，可重复选择。");
            });
            let mut add = None;
            egui::ScrollArea::vertical()
                .id_salt("recent")
                .max_height(height)
                .show(ui, |ui| {
                    for path in &dialog.recent {
                        if ui
                            .add(Button::new(path).truncate())
                            .on_hover_text(path)
                            .clicked()
                        {
                            add = Some(path.clone());
                        }
                    }
                });
            if let Some(path) = add
                && let Err(e) = dialog.append(&path)
            {
                dialog.feedback = e.to_string();
            }
            ui.horizontal(|ui| {
                // 多行粘贴时固定输入区高度，避免把顺序列表和确认按钮推到屏幕外。
                let width = (ui.available_width() - 94.).max(130.);
                egui::ScrollArea::vertical()
                    .id_salt("clip_paths")
                    .max_width(width)
                    .max_height(height.min(82.))
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut dialog.typed)
                                .hint_text(
                                    "后端输出目录内的相对路径，每行一段\n示例  clips/scene_01.mp4",
                                )
                                .char_limit(MAX_JSON)
                                .desired_rows(2)
                                .desired_width(width),
                        );
                    });
                if ui.button("加入清单").clicked() {
                    match dialog.append(&dialog.typed.clone()) {
                        Ok(()) => dialog.typed.clear(),
                        Err(e) => dialog.feedback = e.to_string(),
                    }
                }
            });
            ui.separator();
            ui.strong(format!("拼接顺序  {} / {LIMIT}", dialog.paths.len()));
            dialog.order(ui, height);
            if !dialog.feedback.is_empty() {
                ui.label(&dialog.feedback);
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !dialog.paths.is_empty() && dialog.typed.is_empty() && !self.working(),
                        Button::new("创建拼接工作流"),
                    )
                    .on_disabled_hover_text("请先把路径加入清单，或清空未加入的输入")
                    .clicked()
                {
                    match build(&dialog.paths, &self.catalog) {
                        Ok(doc) => {
                            self.add_document(doc, None);
                            self.saved = V::Null;
                            self.dirty = Some(true);
                            self.status = "已创建拼接工作流，核对清单后再运行".into();
                            close = true;
                        }
                        Err(e) => dialog.feedback = e.to_string(),
                    }
                }
                if ui.button("取消").clicked() {
                    close = true;
                }
            });
        });
        if !close && !modal.should_close() {
            self.segments = Some(dialog);
        }
    }
}

#[cfg(test)]
mod tests;
