//! MMAudio 文本时间线的 CPU 编辑器。各段独立排一行，允许重叠、间隙和乱序。
//! 只重写用户改动的字节区间，保留未识别行、换行、缩进、备用帧率和旧稿。
use super::*;
use crate::loop_video::{self, range_parts};
use egui::{Align2, FontId, Rect, Sense, Stroke, StrokeKind, pos2};
use std::ops::Range;
mod blocks;
mod portable;

const MAX_SECONDS: f64 = 100_000_000.;
const LIMIT: usize = 256 * 1024;
const MAX_ROWS: usize = 256;

struct Cue {
    line: usize,
    // 完整段从行首起，不含末行的换行。source[2] 只指向可编辑正文及连续续行。
    block: Range<usize>,
    source: [Range<usize>; 3],
    original: [f64; 2],
    times: [f64; 2],
    body: String,
}

/// 每一项都是原行的切片。先记录相对字节范围再生成草稿，UTF-8 中文和
/// 同一行重复出现的数字都不会干扰定位。遇到超限内容仍可退回原有文本编辑。
fn parse_rows(raw: &str) -> Result<Vec<Cue>> {
    ensure!(raw.len() <= LIMIT, "时间线超过 256 KiB，请使用文本编辑");
    let mut offset = 0;
    let mut rows = vec![];
    let mut extending = false;
    for (i, full) in raw.split_inclusive('\n').enumerate() {
        let line = full.strip_suffix('\n').unwrap_or(full);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some((a, b, body, times)) = range_parts(line) {
            ensure!(
                times[1] <= MAX_SECONDS,
                "第 {} 行时间范围过大，请使用文本编辑",
                i + 1
            );
            ensure!(rows.len() < MAX_ROWS, "超过 256 个时段，请使用文本编辑");
            let span = |v: &str| {
                let start = offset + (v.as_ptr() as usize - line.as_ptr() as usize);
                start..start + v.len()
            };
            let words = body.trim_start().trim_end();
            rows.push(Cue {
                line: i + 1,
                block: offset..offset + line.len(),
                source: [span(a), span(b), span(words)],
                original: times,
                times,
                body: String::new(),
            });
            extending = true;
        } else if extending && blocks::continues(line) {
            // 只延长范围，全部扫描结束后一次取正文，避免长段反复拼接。
            let row = rows.last_mut().unwrap();
            row.block.end = offset + line.len();
            row.source[2].end = row.block.end;
        } else {
            extending = false;
        }
        offset += full.len();
    }
    for row in &mut rows {
        row.body = raw[row.source[2].clone()].replace("\r\n", "\n");
    }
    Ok(rows)
}

#[derive(Clone, Copy)]
enum Handle {
    Start,
    End,
    Move,
}

#[derive(Clone, Copy)]
struct Drag {
    index: usize,
    handle: Handle,
    initial: [f64; 2],
    scale: f64,
    origin_x: f32,
}

impl Drag {
    /// 指针相对按下时的位置采样，不累加帧间取整误差。平移限制在非负范围，
    /// 拖端点始终为另一端留出至少一毫秒。精确输入不受鼠标网格的限制。
    fn moved(self, dx: f32) -> [f64; 2] {
        let [a, b] = self.initial;
        let d = (f64::from(dx) * self.scale * 100.).round() / 100.;
        if d == 0. {
            return self.initial;
        }
        // 避免把 0.1 + 0.2 产生的浮点尾数写回工作流。夹到边界时保留
        // 原始精度，极短时段若因取整坍缩则沿用原值。
        let tidy = |v: f64| (v * 1e9).round() / 1e9;
        let pair = match self.handle {
            Handle::Start => [tidy(a + d).clamp(0., (b - 0.001).max(0.)), b],
            Handle::End => [
                a,
                tidy(b + d).clamp((a + 0.001).min(MAX_SECONDS), MAX_SECONDS),
            ],
            Handle::Move => {
                let shift = d.clamp(-a, MAX_SECONDS - b);
                if shift == 0. {
                    return self.initial;
                }
                [tidy(a + shift).max(0.), tidy(b + shift).min(MAX_SECONDS)]
            }
        };
        if pair[0] < pair[1] {
            pair
        } else {
            self.initial
        }
    }
}

pub(super) struct Editor {
    idx: usize,
    scope: Option<String>,
    tab: u64,
    before: V,
    // before 只做并发检测；结构变化后要从新草稿重建行号和偏移，不能复用旧索引。
    raw: String,
    // 不同打开会话必须隔离文本框的选区和局部撤销，尤其是点击取消再进入时。
    session: egui::Id,
    revision: u64,
    confirm_delete: bool,
    rows: Vec<Cue>,
    portable: Option<portable::Draft>,
    active: usize,
    drag: Option<Drag>,
    end: f64,
    fields: [String; 2],
    reveal: bool,
    error: Option<String>,
    pub(super) frames: usize,
    #[cfg(test)]
    bars: Vec<Rect>,
}

impl Editor {
    fn new(app: &App, idx: usize) -> Result<Self> {
        let n = &app.g()["nodes"][idx];
        ensure!(loop_video::timeline(n), "请选择已有的音频时间线节点");
        ensure!(!timeline_recovery::wired(n), "时间线由上游提供");
        let named = &n["widgets_values_named"];
        ensure!(
            named.is_null()
                || (named.is_object()
                    && (named.get("timeline").is_none()
                        || named["timeline"] == n["widgets_values"][1])),
            "时间线正文与具名副本不一致，请先核对原文"
        );
        let raw = text(&n["widgets_values"][1]);
        let rows = parse_rows(raw)?;
        let end = rows.iter().map(|row| row.times[1]).fold(1., f64::max) * 1.1;
        Ok(Self {
            idx,
            scope: app.current_id(),
            tab: app.tabs.id(),
            before: n.clone(),
            active: 0,
            fields: rows
                .first()
                .map(|r| r.times.map(|v| v.to_string()))
                .unwrap_or_default(),
            raw: raw.to_owned(),
            session: egui::Id::unique(("cue-session", uuid::Uuid::new_v4())),
            revision: 0,
            confirm_delete: false,
            rows,
            portable: None,
            drag: None,
            end,
            reveal: false,
            error: None,
            frames: 0,
            #[cfg(test)]
            bars: vec![],
        })
    }

    fn ready(&self) -> bool {
        self.rows.is_empty() || self.valid_fields().is_some()
    }

    fn select(&mut self, i: usize) {
        self.confirm_delete = false;
        self.active = i;
        self.fields = self.rows[i].times.map(|v| v.to_string());
    }

    fn valid_fields(&self) -> Option<[f64; 2]> {
        let [a, b] = self.fields.each_ref().map(|s| s.trim().parse::<f64>().ok());
        let (a, b) = (a?, b?);
        (a >= 0. && b > a && b <= MAX_SECONDS).then_some([if a == 0. { 0. } else { a }, b])
    }

    /// 倒序替换使前面未处理的字节偏移保持稳定。只改命中的字段，不能把
    /// 另外十几个非时段行当作无关文本丢弃，也不能静默合并或重排重叠时段。
    fn render(&self) -> Result<String> {
        let raw = self.raw.as_str();
        let mut result = raw.to_owned();
        for row in self.rows.iter().rev() {
            let [a, b] = row.times;
            ensure!(
                a >= 0. && b > a && b <= MAX_SECONDS,
                "第 {} 行的结束时间应晚于起始时间",
                row.line
            );
            if let Some(body) = row.encode(raw)? {
                result.replace_range(row.source[2].clone(), &body);
            }
            for j in [1, 0] {
                if row.times[j] != row.original[j] {
                    result.replace_range(row.source[j].clone(), &row.times[j].to_string());
                }
            }
            ensure!(result.len() <= LIMIT, "修改后的时间线超过 256 KiB");
        }
        Ok(result)
    }

    fn overview(&self, ui: &mut Ui) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.), Sense::hover());
        let p = ui.painter_at(r);
        for i in 0..=5 {
            let x = egui::lerp(r.x_range(), i as f32 / 5.);
            let anchor = match i {
                0 => Align2::LEFT_TOP,
                5 => Align2::RIGHT_TOP,
                _ => Align2::CENTER_TOP,
            };
            p.text(
                pos2(x, r.top()),
                anchor,
                format!("{:.2} s", self.end * i as f64 / 5.),
                FontId::proportional(12.),
                C::LIGHT_GRAY,
            );
            p.line_segment(
                [pos2(x, r.bottom() - 10.), pos2(x, r.bottom())],
                (1., C::GRAY),
            );
        }
        p.line_segment([r.left_bottom(), r.right_bottom()], (1., C::GRAY));
    }

    fn track(&mut self, ui: &mut Ui, i: usize) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::hover());
        let span = self.rows[i].times;
        let end = self.end;
        let x = |t: f64| r.left() + (t / end).clamp(0., 1.) as f32 * r.width();
        let bounds = |span: [f64; 2]| {
            let left = x(span[0]).min(r.right() - 5.);
            Rect::from_min_max(
                pos2(left, r.top() + 2.),
                pos2(x(span[1]).max(left + 5.), r.bottom() - 2.),
            )
        };
        let bar = bounds(span);
        let response = ui.interact(
            bar,
            ui.scope_id().with(("cue", self.revision, i)),
            Sense::click_and_drag(),
        );
        let origin = ui
            .input(|inp| inp.pointer.press_origin())
            .or(response.hover_pos())
            .unwrap_or(bar.center());
        let grip = 8_f32.min(bar.width() * 0.25);
        let handle = if origin.x <= bar.left() + grip {
            Handle::Start
        } else if origin.x >= bar.right() - grip {
            Handle::End
        } else {
            Handle::Move
        };
        if self.valid_fields().is_some() {
            if response.clicked() || response.drag_started() {
                self.select(i);
            }
            if response.drag_started() {
                self.drag = Some(Drag {
                    index: i,
                    handle,
                    initial: span,
                    origin_x: origin.x,
                    scale: self.end / f64::from(r.width().max(1.)),
                });
            }
            if let Some(drag) = self.drag.filter(|d| d.index == i) {
                // 释放帧的 total_drag_delta 已经为空。按下时保存横坐标，
                // 把最后一条指针事件也计入结果，避免低帧率下松手回跳。
                if let Some(pos) = response.interact_pointer_pos() {
                    self.rows[i].times = drag.moved(pos.x - drag.origin_x);
                    self.select(i);
                }
                if response.drag_stopped() || !ui.input(|inp| inp.pointer.primary_down()) {
                    self.drag = None;
                    self.end = self.end.max(self.rows[i].times[1] * 1.05);
                }
            }
        }
        // 命中检测沿用上一帧位置，绘制立即跟随本帧指针。
        let span = self.rows[i].times;
        let bar = bounds(span);
        #[cfg(test)]
        {
            self.bars[i] = bar;
        }
        let active = i == self.active;
        if active && self.reveal {
            ui.scroll_to_rect(r, None);
            self.reveal = false;
        }
        let p = ui.painter_at(r);
        p.rect_filled(r, 4., C::from_rgb(34, 38, 48));
        let tint = if active {
            C::from_rgb(53, 112, 192)
        } else {
            C::from_rgb(46, 84, 108)
        };
        p.rect_filled(bar, 4., tint);
        if active || response.hovered() {
            p.rect_stroke(
                bar,
                4.,
                Stroke::new(1., C::from_rgb(150, 210, 255)),
                StrokeKind::Inside,
            );
            if bar.width() > 18. {
                for x in [bar.left() + 5., bar.right() - 5.] {
                    p.line_segment(
                        [pos2(x, bar.top() + 9.), pos2(x, bar.bottom() - 9.)],
                        (2., C::WHITE),
                    );
                }
            }
        }
        let cue = &self.rows[i];
        if bar.width() > 32. {
            // 色条只容纳一行。多行居中会把首尾行裁掉，让中间的续文看起来
            // 像标题。仅为可见的摘要排版，完整内容留在悬浮提示和下方编辑框。
            let title = cue
                .body
                .lines()
                .find(|s| !s.trim().is_empty())
                .unwrap_or("未填写提示词");
            let mut job = egui::text::LayoutJob::simple_singleline(
                title.trim().chars().take(96).collect(),
                FontId::proportional(13.),
                C::WHITE,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(bar.width() - 20.);
            let galley = p.layout_job(job);
            let at = bar.left_center() + vec2(10., -0.5 * galley.size().y);
            p.with_clip_rect(bar.shrink2(vec2(9., 0.)).intersect(p.clip_rect()))
                .galley(at, galley, C::WHITE);
        }
        response
            .on_hover_cursor(match handle {
                Handle::Move => egui::CursorIcon::Grab,
                _ => egui::CursorIcon::ResizeHorizontal,
            })
            .on_hover_text(format!(
                "第 {} 行   {} – {} 秒\n{}",
                cue.line,
                span[0],
                span[1],
                cue.body.chars().take(200).collect::<String>()
            ));
    }

    fn panel(&mut self, ctx: &egui::Context, ui: &mut Ui, app: &App) {
        ui.horizontal_wrapped(|ui| {
            ui.heading("音频时段");
            if let Some(row) = self.rows.get(self.active) {
                ui.weak(format!("第 {} 行  /  {} 个时段", row.line, self.rows.len()));
            }
        });
        ui.label("拖动色条平移时段，拖动两端调整范围。时间单位为秒。");
        if let Some(id) = timeline_recovery::rate_source(app, &self.before) {
            ui.colored_label(BLUE, format!("编辑现稿 · 帧率来自 #{id} · 备用栏原文不变"));
        } else if loop_video::invalid(&self.before) {
            ui.colored_label(
                C::LIGHT_YELLOW,
                "仅编辑现稿。原帧率栏和生成策略仍需在属性中核对。",
            );
        }
        self.block_controls(ui);
        if self.rows.is_empty() {
            ui.weak("暂无时段。新增第一段将保留已有文字。");
        } else {
            self.overview(ui);
            #[cfg(test)]
            self.bars.resize(self.rows.len(), Rect::NOTHING);
            egui::ScrollArea::vertical()
                .id_salt(("time-tracks", self.tab, self.idx))
                .max_height((ctx.content_rect().height() - 455.).clamp(48., 330.))
                .show(ui, |ui| {
                    for i in 0..self.rows.len() {
                        self.track(ui, i);
                    }
                });
            ui.separator();
            let i = self.active;
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        i > 0 && self.valid_fields().is_some(),
                        Button::new("上一段"),
                    )
                    .clicked()
                {
                    self.select(i - 1);
                    self.reveal = true;
                }
                if ui
                    .add_enabled(
                        i + 1 < self.rows.len() && self.valid_fields().is_some(),
                        Button::new("下一段"),
                    )
                    .clicked()
                {
                    self.select(i + 1);
                    self.reveal = true;
                }
                for (j, name) in ["开始", "结束"].into_iter().enumerate() {
                    ui.label(name);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.fields[j])
                            .id_salt(("cue-time", self.session, self.revision, self.active, j))
                            .desired_width(95.)
                            .char_limit(32),
                    );
                }
                if let Some(times) = self.valid_fields() {
                    self.rows[self.active].times = times;
                    if self.drag.is_none() && times[1] > self.end {
                        self.end = times[1] * 1.1;
                    }
                    ui.weak(format!("时长 {:.3} 秒", times[1] - times[0]));
                } else {
                    ui.colored_label(C::LIGHT_RED, "请检查起止时间");
                }
            });
            let row = &mut self.rows[self.active];
            ui.weak("提示词与续行 · 空行、注释和下一时段分开保留");
            // 结构操作后，同一序号可能已指向别的段。隔离光标和文本撤销状态，
            // 避免 Ctrl+Z 把上一个时段的提示词带进新段。
            egui::ScrollArea::vertical()
                .id_salt(("cue-text", self.tab, self.idx, self.revision, self.active))
                .max_height((ctx.content_rect().height() * 0.14).clamp(52., 126.))
                .show(ui, |ui| {
                    if ui
                        .add(
                            egui::TextEdit::multiline(&mut row.body)
                                .id_salt(("cue-body", self.session, self.revision, self.active))
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .char_limit(LIMIT)
                                .hint_text("输入提示词，按回车添加续行"),
                        )
                        .changed()
                    {
                        self.error = None;
                        self.confirm_delete = false;
                    }
                });
        }
    }

    /// 应用与取消固定在滚动区下方，触控板滚动时不移动按钮。
    fn footer(&mut self, ui: &mut Ui) -> (bool, bool, bool) {
        let mut standard = false;
        let mut close = false;
        let mut apply = false;
        ui.horizontal_wrapped(|ui| {
            let valid = self.ready() && self.drag.is_none() && !self.confirm_delete;
            apply = ui
                .add_enabled(
                    valid,
                    Button::new("应用时段").fill(C::from_rgb(46, 90, 175)),
                )
                .clicked();
            close = ui.button("取消").clicked();
            standard = ui
                .add_enabled(
                    valid && !self.rows.is_empty() && self.scope.is_none(),
                    Button::new("标准节点副本…"),
                )
                .on_hover_text("使用现稿生成独立的标准 MMAudio 试听图，原片混流保留在原标签")
                .clicked();
            ui.weak("应用后可用 Ctrl+Z 整体撤销");
        });
        if let Some(message) = &self.error {
            ui.colored_label(C::LIGHT_RED, message);
        }
        (close, apply, standard)
    }

    fn current(&self, app: &App) -> bool {
        app.tabs.id() == self.tab
            && app.current_id() == self.scope
            && app.g()["nodes"][self.idx] == self.before
    }
}

impl App {
    pub(crate) fn open_timing(&mut self) -> Result<()> {
        let idx = *self.canvas.selected.last().context("请先选中音频时间线")?;
        self.timing = Some(Editor::new(self, idx)?);
        Ok(())
    }

    /// 命令行与人工操作共用确认页。启动和探测都不触发转换或排队。
    pub(crate) fn open_audio_copy(&mut self) -> Result<()> {
        let idx = *self.canvas.selected.last().context("请先选中音频时间线")?;
        let mut edit = Editor::new(self, idx)?;
        ensure!(
            edit.scope.is_none() && !edit.rows.is_empty(),
            "请选择根画布中有时段的音频时间线"
        );
        edit.portable = Some(portable::Draft::new(&edit, self));
        self.timing = Some(edit);
        Ok(())
    }

    /// 仅同步 timeline 的两个副本，避免重新生成具名表时修复或覆盖旧稿。
    fn apply_timing(&mut self, edit: &Editor) -> Result<()> {
        ensure!(edit.current(self), "目标节点已更改，请重新打开时段编辑器");
        ensure!(
            edit.ready() && !edit.confirm_delete,
            "请先确认操作并检查起止时间"
        );
        let body = edit.render()?;
        if edit.before["widgets_values"][1] == body {
            return Ok(());
        }
        self.checkpoint();
        let node = &mut self.edit()["nodes"][edit.idx];
        node["widgets_values"][1] = json!(body);
        if node["widgets_values_named"].is_object() {
            node["widgets_values_named"]["timeline"] = json!(body);
        }
        self.schedule_triggers(edit.idx);
        self.status = "已更新音频时段 · Ctrl+Z 撤销".into();
        Ok(())
    }

    pub(super) fn timing_window(&mut self, ctx: &egui::Context) {
        let Some(mut edit) = self.timing.take() else {
            return;
        };
        if !edit.current(self) {
            self.status = "目标节点已变化，未应用时段草稿".into();
            return;
        }
        edit.frames += 1;
        if let Some(draft) = edit.portable.take() {
            draft.window(ctx, edit, self);
            return;
        }
        let modal = egui::Modal::new(egui::Id::unique("audio-spans")).show(ctx, |ui| {
            // 先固定弹窗宽度再创建滚动区；反过来会沿用浮层初始尺寸，
            // 将大窗口的正文和应用按钮也裁掉。仅在矮窗口才需要外层滚动。
            let size = ctx.content_rect().size();
            ui.set_width((size.x - 80.).clamp(280., 780.));
            if size.y < 540. || size.x < 630. {
                let height = (size.y - 124.).max(100.);
                ui.set_max_height((size.y - 36.).max(130.));
                egui::ScrollArea::vertical()
                    .id_salt(("audio-spans", edit.session))
                    .max_height(height)
                    .show(ui, |ui| edit.panel(ctx, ui, self));
            } else {
                edit.panel(ctx, ui, self);
            }
            edit.footer(ui)
        });
        let (cancel, apply, standard) = modal.inner;
        if standard {
            if edit.render().is_ok_and(|body| body == edit.raw) {
                edit.portable = Some(portable::Draft::new(&edit, self));
            } else {
                edit.error = Some("请先应用时段修改，再创建副本".into());
            }
            self.timing = Some(edit);
        } else if apply {
            if let Err(e) = self.apply_timing(&edit) {
                edit.error = Some(e.to_string());
                self.timing = Some(edit);
            }
        } else if !cancel && !modal.should_close() {
            self.timing = Some(edit);
        }
    }
}

#[cfg(test)]
#[path = "timing_tests.rs"]
mod tests;
