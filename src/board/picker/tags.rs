//! 手动选图的逐帖标签草稿。跨页只保留用户修改过的文字及其来源，
//! 不缓存纹理，不请求详情。列表选择与逐图编辑独立，原始抽取候选始终只读。
use super::{Format, Post};
use crate::graph::text;
use egui::{Button, Context, Rect, Response, Ui, vec2};
use std::collections::BTreeMap;

struct Draft {
    source: Post,
    rows: [String; 5],
    copy_format: Format,
    copied: bool,
}

#[derive(Default)]
pub(super) struct Edits {
    saved: BTreeMap<String, Post>,
    active: Option<Draft>,
}

impl Edits {
    /// 对同一原帖的已选项和可见卡片统一查找，因此重置不会改变选中顺序。
    pub(super) fn post<'a>(&'a self, source: &'a Post) -> &'a Post {
        self.saved
            .get(&source.id)
            .filter(|p| p.same_source(source))
            .unwrap_or(source)
    }

    fn open(&mut self, source: &Post, format: &Format) {
        self.active = Some(Draft {
            source: source.clone(),
            rows: self.post(source).rows(),
            copy_format: format.clone(),
            copied: false,
        });
    }

    fn commit(&mut self, draft: Draft) {
        let post = draft.source.retag(&draft.rows);
        if post.rows() == draft.source.rows() {
            self.saved.remove(&post.id);
        } else {
            self.saved.insert(post.id.clone(), post);
        }
    }

    /// 叠在缩略图上的编辑按钮不参与网格测量，也不应把一次点击传给卡片选择。
    pub(super) fn button(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        source: &Post,
        format: &Format,
        card: &Response,
    ) -> bool {
        let changed = self
            .saved
            .get(&source.id)
            .is_some_and(|p| p.same_source(source));
        let rect = Rect::from_min_size(area.right_top() - vec2(66., 0.), vec2(66., 23.));
        let edit = ui.place(
            rect,
            Button::new(if changed { "已编辑" } else { "编辑标签" }),
        );
        if edit.clicked() || edit.secondary_clicked() || card.secondary_clicked() {
            self.open(source, format);
            ui.ctx().request_repaint();
            return true;
        }
        false
    }

    /// 用同一层弹窗替换网格，避免 Esc 关闭编辑器时连同父选择器一起取消。
    pub(super) fn show(&mut self, ctx: &Context) -> bool {
        let Some(mut draft) = self.active.take() else {
            return false;
        };
        let mut apply = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("board-edit-tags")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 56.).clamp(260., 620.));
            ui.heading(format!("编辑标签 · #{}", draft.source.id));
            ui.weak("空格分隔标签，词内用下划线。勾选项只影响复制，空选包含全部类别。");
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 195.).max(100.))
                .show(ui, |ui| {
                    for (i, name) in ["画师", "作品", "角色", "常规", "元信息"]
                        .iter()
                        .enumerate()
                    {
                        ui.horizontal(|ui| {
                            draft.copied &= !ui
                                .checkbox(&mut draft.copy_format.categories[i], *name)
                                .changed();
                            let field = egui::TextEdit::singleline(&mut draft.rows[i])
                                .id_salt(("board-tags", &draft.source.id, i))
                                .desired_width(ui.available_width());
                            draft.copied &= !ui.add(field).changed();
                        });
                    }
                    ui.separator();
                    let selection = draft
                        .source
                        .retag(&draft.rows)
                        .selection(&draft.copy_format);
                    let prompt = text(&selection["prompt"]);
                    ui.label("复制预览");
                    ui.add(egui::Label::new(prompt).selectable(true).wrap());
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(!prompt.trim().is_empty(), Button::new("复制标签"))
                            .clicked()
                        {
                            ctx.copy_text(prompt.to_owned());
                            draft.copied = true;
                        }
                        if ui.button("重置标签").clicked() {
                            draft.rows = draft.source.rows();
                            draft.copied = false;
                        }
                        if draft.copied {
                            ui.weak("已复制");
                        }
                    });
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                apply = ui.button("应用到本图").clicked();
                cancel = ui.button("放弃修改").clicked();
                ui.weak("只影响手动选图，确认列表后写入工作流。");
            });
        });
        if apply {
            self.commit(draft);
        } else if !cancel && !modal.should_close() {
            self.active = Some(draft);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Outcome, Picker};
    use super::*;
    use egui::{Event, FullOutput, OutputCommand, PointerButton, Pos2, RawInput};
    use serde_json::{Value, json};

    fn frame(ctx: &Context, picker: &mut Picker, events: Vec<Event>) -> FullOutput {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 900.))),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw, |_| {
            assert!(matches!(picker.show(ctx), Outcome::Pending))
        });
        output.textures_delta.clear();
        output
    }

    /// 只检查 egui 发送的复制命令，不读写桌面剪贴板。
    fn click(ctx: &Context, picker: &mut Picker, label: &str) -> Vec<OutputCommand> {
        for _ in 0..4 {
            frame(ctx, picker, vec![]);
        }
        let pos = frame(ctx, picker, vec![])
            .shapes
            .iter()
            .find_map(|shape| {
                if let egui::Shape::Text(t) = &shape.shape
                    && t.galley.text() == label
                {
                    return Some(t.pos + t.galley.size() * 0.5);
                }
                None
            })
            .unwrap_or_else(|| panic!("找不到按钮 {label}"));
        let press = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(ctx, picker, vec![Event::PointerMoved(pos), press(true)]);
        frame(ctx, picker, vec![press(false)])
            .platform_output
            .commands
    }

    #[test]
    fn gallery_tags_copy_edit_reset_ui() {
        let ctx = Context::default();
        let mut picker = Picker::new("", 0, &Value::Null);
        let post = Post::tag_fixture();
        picker.items.push(post.clone());
        picker.textures.push(None);
        click(&ctx, &mut picker, "编辑标签");
        let draft = picker.edits.active.as_mut().unwrap();
        draft.rows[0] = "name duplicate".into();
        draft.rows[3] = "duplicate red_sky tree_(leaf) OMIT_ME".into();
        let output = click(&ctx, &mut picker, "复制标签");
        assert!(
            output
                .iter()
                .any(|c| matches!(c,OutputCommand::CopyText(s) if s == r"red sky, tree \(leaf\)"))
        );
        assert!(picker.chosen.is_empty() && picker.edits.saved.is_empty());
        click(&ctx, &mut picker, "应用到本图");
        assert!(picker.chosen.is_empty() && picker.edits.active.is_none());
        picker.chosen.insert((1, 0, post.id.clone()), post.clone());
        let mut raw = json!("{}");
        picker.apply(&mut raw, true).unwrap();
        let item = &serde_json::from_str::<Value>(raw.as_str().unwrap()).unwrap()["selections"][0];
        assert_eq!(item["prompt"], r"red sky, tree \(leaf\)");
        assert_eq!(item["image_url"], post.original);
        assert_eq!(picker.items[0].rows()[3], "blue_sky");
        click(&ctx, &mut picker, "已编辑");
        click(&ctx, &mut picker, "重置标签");
        click(&ctx, &mut picker, "放弃修改");
        assert_eq!(picker.edits.saved.len(), 1);
        click(&ctx, &mut picker, "已编辑");
        click(&ctx, &mut picker, "重置标签");
        click(&ctx, &mut picker, "应用到本图");
        assert!(picker.edits.saved.is_empty() && picker.request.is_none());
        assert_eq!(picker.chosen.len(), 1);
        picker.apply(&mut raw, true).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(raw.as_str().unwrap()).unwrap()["selections"][0]["prompt"],
            "blue sky"
        );
    }

    #[test]
    fn gallery_tags_manual_only_and_source_guard() {
        let mut picker = Picker::new("", 0, &Value::Null);
        let source = Post::tag_fixture();
        picker.edits.open(&source, &picker.format);
        let mut draft = picker.edits.active.take().unwrap();
        draft.rows[3] = "new_tag".into();
        picker.edits.commit(draft);
        picker.page += 1;
        assert_eq!(picker.edits.post(&source).rows()[3], "new_tag");
        let mut changed = source.clone();
        changed.original.push_str("?replaced");
        assert_eq!(picker.edits.post(&changed).rows()[3], "blue_sky");
        // 整页候选必须来自首次解析的标签，手改文字不会进入按种子抽取。
        picker.page_draw = true;
        picker.items.push(source);
        picker.active = Some(picker.query.clone());
        let ctx = Context::default();
        picker.textures.push(Some(ctx.load_texture(
            "fixture",
            egui::ColorImage::filled([2, 2], egui::Color32::WHITE),
            egui::TextureOptions::LINEAR,
        )));
        let mut raw = json!("{}");
        picker.apply_page(&mut raw).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(raw.as_str().unwrap()).unwrap()["selections"][0]["prompt"],
            "blue sky"
        );
    }
}
