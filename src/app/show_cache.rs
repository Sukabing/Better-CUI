//! 原插件 notify 只更新 PNG 中的 widgets_values，具名副本有时仍是上次排队前的文字。
//! 画布按原协议显示位置值。只有用户明确选择后，分镜和图库才可复用冲突的文本。
use super::*;
use crate::extensions::{SHOW, display_item};

/// 不把一次批量执行拆成若干互不相关的稿件。源数组和具名字段都必须是单项。
fn pair_of_texts(n: &V) -> Option<[&str; 2]> {
    let [value] = list(&n["widgets_values"]) else {
        return None;
    };
    let named = n["widgets_values_named"].as_object()?;
    if n["type"] != SHOW || named.len() != 1 {
        return None;
    }
    let a = display_item(value)?;
    let b = display_item(named.get("text_0")?)?;
    (a != b && !a.trim().is_empty()).then_some([a, b])
}

/// 保留目标字段原有的列表或字符串包装。只更新被替换的一份，
/// 不修改输入连线、执行图参数或其他插件字段。
pub(super) fn resolved(n: &V, use_canvas: bool) -> Option<V> {
    let [a, b] = pair_of_texts(n)?;
    let body = if use_canvas { a } else { b };
    if body.trim().is_empty() {
        return None;
    }
    let mut out = n.clone();
    let target = if use_canvas {
        &mut out["widgets_values_named"]["text_0"]
    } else {
        &mut out["widgets_values"][0]
    };
    *target = if target.is_array() {
        json!([body])
    } else {
        json!(body)
    };
    Some(out)
}

pub(super) fn choose(ui: &mut Ui, node: &V) -> Option<V> {
    let pair = pair_of_texts(node)?;
    ui.colored_label(C::LIGHT_YELLOW, "ShowText 有两份不同的显示记录");
    ui.weak("选定后两处使用同一份全文，可撤销。不会运行节点或自动选图。");
    for (i, label) in ["画布文字", "具名副本"].iter().enumerate() {
        let body = pair[i];
        let use_it = ui
            .push_id(("show-text", i), |ui| {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.strong(*label);
                    if ui.small_button("复制全文").clicked() {
                        ui.ctx().copy_text(body.to_owned());
                    }
                });
                // 限制排版开销。预览截断时仍复制、保留原文，包括首尾空白及换行。
                let mut preview = body.chars().take(240).collect::<String>();
                if preview.len() < body.len() {
                    preview.push('…');
                }
                let empty = body.trim().is_empty();
                if empty {
                    ui.weak("空白内容");
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(108.)
                        .id_salt("preview")
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(preview).wrap().selectable(true));
                        });
                }
                ui.add_enabled(!empty, Button::new(format!("采用{label}")))
                    .clicked()
            })
            .inner;
        if use_it {
            return resolved(node, i == 0);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::single_display;

    fn example() -> V {
        json!({"id":8,"type":SHOW,"pos":[120,160],"size":[300,180],"inputs":[{"name":"text","type":"STRING","link":null}],
            "widgets_values":[["  new\r\nline  "]],"widgets_values_named":{"text_0":"old"}})
    }

    #[test]
    fn show_cache_pick_undo_and_reopen() -> Result<()> {
        use super::super::tests::{gesture, text_control, tick};
        let node = example();
        assert!(single_display(&node).is_none());
        for (label, body) in [("采用画布文字", "  new\r\nline  "), ("采用具名副本", "old")]
        {
            let original = json!({"nodes":[node],"links":[]});
            let mut app = App::new(original.clone(), None, String::new());
            app.inspect_node("8")?;
            let ctx = egui::Context::default();
            for _ in 0..3 {
                tick(&ctx, &mut app, vec![]);
            }
            let at = text_control(&ctx, &mut app, label, 1100.);
            assert_eq!(app.doc, original);
            gesture(&ctx, &mut app, at, at);
            let updated = &app.doc["nodes"][0];
            assert_eq!(single_display(updated), Some(body));
            assert_eq!(updated["widgets_values"], json!([[body]]));
            assert_eq!(updated["widgets_values_named"]["text_0"], body);
            assert_eq!(updated["inputs"], node["inputs"]);
            assert_eq!(parse(&app.doc.to_string())?, app.doc);
            assert!(app.serial == 0 && app.undo.len() == 1);
            app.history(false);
            assert_eq!(app.doc, original);
        }
        Ok(())
    }

    #[test]
    fn show_cache_never_flattens_batches() {
        for item in [
            json!([["a", "b"]]),
            json!(["a", "b"]),
            json!([[["a"]]]),
            json!([[""]]),
        ] {
            let mut n = example();
            n["widgets_values"] = item;
            assert!(resolved(&n, true).is_none());
        }
        let mut n = example();
        n["widgets_values_named"]["text_1"] = json!("more");
        assert!(resolved(&n, true).is_none());
    }
}
