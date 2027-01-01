//! 旧版音频时间线的文本恢复。帧率插槽中可能存在一份完整的替代稿件。
//! 不猜测哪一版更新，只有显式选择才用普通 Note 保存未选稿件。
use super::*;
use crate::loop_video::{self, old_draft, spans};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    Current,
    Old,
}

/// 两行采用同一时间刻度，避免把时长差异藏在各自的缩放比例中。
/// 文稿可能来自未经检查的工作流，限制绘制与排版开销，复制时仍用原文。
fn preview(ui: &mut Ui, title: &str, body: &str, end: f64, color: C) {
    let count = spans(body).count();
    ui.horizontal_wrapped(|ui| {
        ui.strong(title);
        if count > 0 {
            ui.weak(format!("{count} 段"));
        }
        if ui.small_button("复制全文").clicked() {
            ui.ctx().copy_text(body.to_owned());
        }
    });
    if count > 0 && end > 0. {
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 9.), egui::Sense::hover());
        let paint = ui.painter_at(rect);
        paint.rect_filled(rect, 2., ui.visuals().extreme_bg_color);
        let x = |time: f64| rect.left() + (time / end) as f32 * rect.width();
        for (a, b) in spans(body).take(256) {
            let mut bar = rect;
            bar.min.x = x(a);
            bar.max.x = (x(b) - 1.).max(bar.min.x + 1.);
            paint.rect_filled(bar, 1., color);
        }
        if count > 256 {
            ui.weak("仅绘制前 256 段");
        }
    }
    // 避免很多空行把修复按钮挤出面板，预览截取不改变原始字节。
    let snippet = body
        .chars()
        .take(120)
        .scan(0, |lines, c| {
            *lines += usize::from(c == '\n');
            (*lines < 5).then_some(c)
        })
        .collect::<String>();
    let label = if snippet.len() < body.len() {
        format!("{snippet}…")
    } else {
        snippet
    };
    ui.add(egui::Label::new(label).wrap().selectable(true));
}

/// 与编译器使用相同的双表、端口和作用域检查。只提示实际连线的来源，
/// 文件中的备用帧率可能是另一篇文稿，不能拿来估算视频的实际帧率。
pub(super) fn rate_source(app: &App, node: &V) -> Option<String> {
    if app.sub.is_some()
        || !loop_video::invalid(node)
        || crate::saved_widgets::conflict(node, &app.catalog[loop_video::TIMELINE]).is_some()
    {
        return None;
    }
    let link = loop_video::draft_fps(&app.doc, node, &app.catalog)?;
    Some(link[0].as_str()?.to_owned())
}

pub(super) enum Action {
    Locate(String),
    Repair(Choice),
}

/// 只有主动选择稿件才整理旧参数。定位上游会切换属性面板，本帧必须停止
/// 绘制原节点，避免剩余控件写回新选区。
pub(super) fn panel(app: &App, ui: &mut Ui, node: &V) -> Option<Action> {
    if let Some(source) = rate_source(app, node) {
        let draft = if wired(node) {
            "上游时间线"
        } else {
            "现稿"
        };
        ui.colored_label(BLUE, format!("按接线运行 · 使用{draft}"));
        if ui.link(format!("查看帧率来源  #{source}")).clicked() {
            return Some(Action::Locate(source));
        }
        if node["widgets_values"][3].is_number() {
            ui.weak("旧版数字策略不会推进种子。");
        }
        ui.weak("备用帧率栏不参与采样，原文仍会随工作流提交。断开帧率接线前请先整理参数。");
    } else {
        ui.colored_label(C::LIGHT_YELLOW, loop_video::INVALID);
    }
    repair_controls(ui, node).map(Action::Repair)
}

fn repair_controls(ui: &mut Ui, node: &V) -> Option<Choice> {
    ui.weak("修复时将无效备用帧率改为 24，无效生成策略改为固定。保留所有接线，Ctrl+Z 可撤销。");
    let Some(old) = old_draft(node) else {
        return ui
            .button("修复时间线参数")
            .clicked()
            .then_some(Choice::Current);
    };
    let current = text(&node["widgets_values"][1]);
    let end = spans(old)
        .chain(spans(current))
        .map(|(_, b)| b)
        .fold(0., f64::max);
    ui.weak("未选的文本将作为普通便签保存在同一画布，随工作流一起分享。");
    if end > 0. && end < 1e8 {
        ui.weak(format!("时间范围  0 – {end:.2} 秒"));
    }
    preview(ui, "当前时间线", current, end, BLUE);
    preview(ui, "原帧率栏旧稿", old, end, C::from_rgb(219, 168, 91));
    if ui.button("使用现稿，修复参数").clicked() {
        return Some(Choice::Current);
    }
    let linked = wired(node);
    if linked {
        ui.weak("时间线已接线，不能用旧稿替换。");
    }
    ui.add_enabled(!linked, Button::new("使用旧稿，修复参数"))
        .clicked()
        .then_some(Choice::Old)
}

pub(super) fn wired(node: &V) -> bool {
    list(&node["inputs"]).iter().any(|p| {
        !p["link"].is_null() && (p["name"] == "timeline" || p["widget"]["name"] == "timeline")
    })
}

/// 属性面板和兼容副本共用完全相同的时段修复。调用方决定是否写入当前标签。
pub(super) fn repaired(
    source: &V,
    catalog: &V,
    idx: usize,
    choice: Choice,
) -> Result<(V, Option<String>)> {
    let original = &source["nodes"][idx];
    let mut fixed = loop_video::repair(original).context("请重新检查当前时间线")?;
    let mut graph = source.clone();
    let mut backup = None;
    if let Some(old) = old_draft(original) {
        let (title, other) = match choice {
            Choice::Old => {
                ensure!(!wired(original), "已接线的时间线不能替换");
                fixed["widgets_values"][1] = json!(old);
                ("原时间线", text(&original["widgets_values"][1]))
            }
            Choice::Current => ("原帧率栏旧稿", old),
        };
        if !other.is_empty() {
            let bounds = crate::canvas::bounds(original);
            let mut note = crate::notes::create("Note", [bounds.right() + 80., bounds.top() + 30.]);
            note["title"] = json!(format!(
                "音频 #{link} · {title}",
                link = key(&original["id"])
            ));
            note["size"] = json!([390, 260]);
            note["widgets_values"][0] = json!(other);
            note["widgets_values_named"]["text"] = json!(other);
            partial::avoid_overlap(&graph, &mut note)?;
            let slot = insert(&mut graph, note)?;
            backup = Some(key(&graph["nodes"][slot]["id"]));
        }
    } else {
        ensure!(choice == Choice::Current, "没有可恢复的旧稿");
    }
    let meta = crate::controls::editor_meta(original, catalog);
    prompt::sync_named(&mut fixed, meta);
    graph["nodes"][idx] = fixed;
    Ok((graph, backup))
}

impl App {
    /// 先在副本中申请新 ID、避让已有节点并同步两份参数表。任何一步失败时
    /// 原文档和重做历史都不动。便签是前端虚拟节点，不进入 API prompt。
    pub(super) fn recover_timeline(&mut self, idx: usize, choice: Choice) -> Result<()> {
        let (graph, backup) = repaired(self.g(), &self.catalog, idx, choice)?;
        self.checkpoint();
        *self.edit() = graph;
        crate::switches::after_edit(&mut self.doc, self.sub);
        self.schedule_triggers(idx);
        self.status = match backup {
            Some(id) => format!("时间线已修复，另一份稿件保存在便签 #{id}"),
            None => "时间线已修复".to_owned(),
        };
        Ok(())
    }
}
