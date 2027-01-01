//! 在属性面板中编辑节点副本，交给画布统一提交和撤销。目录只取已缓存的文件名。
use super::*;
use egui::{DragValue, Ui};

enum Change {
    Add(String),
    Remove(usize),
    Swap(usize, usize),
}

impl Layout {
    fn apply(&self, n: &mut V, change: Change) {
        let values = n["widgets_values"].as_array_mut().unwrap();
        match change {
            Change::Add(name) => {
                let pos = self
                    .rows
                    .last()
                    .copied()
                    .or(self.header)
                    .map_or(0, |i| i + 1);
                let mut item =
                    json!({"on":!name.is_empty(),"lora":name,"strength":1,"strengthTwo":null});
                if self.dual {
                    item["strengthTwo"] = json!(1);
                }
                values.insert(pos, item);
            }
            Change::Remove(i) => {
                values.remove(i);
            }
            Change::Swap(a, b) => values.swap(a, b),
        }
    }

    fn set_dual(&self, n: &mut V, dual: bool) {
        n["properties"][MODE] = json!(if dual { DUAL } else { SINGLE });
        for &i in &self.rows {
            let row = &mut n["widgets_values"][i];
            row["strengthTwo"] = if dual {
                row["strength"].clone()
            } else {
                V::Null
            };
        }
    }
}

fn weight(ui: &mut Ui, label: &str, row: &mut V, field: &str) {
    let mut strength = row[field].as_f64().unwrap_or(1.);
    ui.label(label);
    if ui.add(DragValue::new(&mut strength).speed(0.05)).changed() && strength.is_finite() {
        row[field] = json!(strength);
    }
}

/// 新增空行时默认禁用，避免用户还在输入文件名时意外提交。
pub(crate) fn editor(ui: &mut Ui, n: &mut V, meta: &V, catalog: &V) {
    let layout = match Layout::read(n, meta) {
        Ok(layout) => layout,
        Err(error) => {
            ui.colored_label(egui::Color32::LIGHT_YELLOW, format!("列表只读 · {error:#}"));
            return;
        }
    };
    let count = layout.rows.len();
    let active = layout
        .rows
        .iter()
        .filter(|&&i| n["widgets_values"][i]["on"] == true)
        .count();
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!("LoRA · {active}/{count} 已启用"));
        if count > 0
            && ui
                .small_button(if active == count {
                    "全部禁用"
                } else {
                    "全部启用"
                })
                .clicked()
        {
            for &i in &layout.rows {
                n["widgets_values"][i]["on"] = json!(active != count);
            }
        }
    });
    let mut dual = layout.dual;
    if ui
        .checkbox(&mut dual, "分别设置模型与 CLIP 权重")
        .on_hover_text("切换模式时 CLIP 权重恢复为模型权重，可撤销。")
        .changed()
    {
        layout.set_dual(n, dual);
    }
    let mut change = None;
    ui.horizontal_wrapped(|ui| {
        if ui.button("新增空行").clicked() {
            change = Some(Change::Add(String::new()));
        }
        let choices = ["LoraLoader", "LoraLoaderModelOnly"]
            .into_iter()
            .map(|class| prompt::options(prompt::spec(&catalog[class], "lora_name")))
            .find(|options| !options.is_empty());
        if let Some(choices) = choices {
            egui::ComboBox::from_id_salt("add")
                .selected_text("从目录添加…")
                .show_ui(ui, |ui| {
                    let height = ui.text_style_height(&egui::TextStyle::Body);
                    egui::ScrollArea::vertical().max_height(240.).show_rows(
                        ui,
                        height,
                        choices.len(),
                        |ui, range| {
                            for item in &choices[range] {
                                if let Some(name) = item.as_str().filter(|s| !s.is_empty())
                                    && ui.selectable_label(false, name).clicked()
                                {
                                    change = Some(Change::Add(name.into()));
                                    ui.close();
                                }
                            }
                        },
                    );
                });
        }
    });
    if count == 0 {
        ui.weak("可手动填写后端 LoRA 目录中的相对路径。");
    }
    for (pos, &i) in layout.rows.iter().enumerate() {
        ui.separator();
        let row = &mut n["widgets_values"][i];
        ui.push_id(i, |ui| {
            let mut on = row["on"] == true;
            ui.horizontal_wrapped(|ui| {
                if ui
                    .checkbox(&mut on, format!("{} · 启用", pos + 1))
                    .changed()
                {
                    row["on"] = json!(on);
                }
                if ui
                    .add_enabled(pos != 0, egui::Button::new("上移"))
                    .clicked()
                {
                    change = Some(Change::Swap(i, layout.rows[pos - 1]));
                }
                if ui
                    .add_enabled(pos + 1 < count, egui::Button::new("下移"))
                    .clicked()
                {
                    change = Some(Change::Swap(i, layout.rows[pos + 1]));
                }
                if ui.small_button("移除").clicked() {
                    change = Some(Change::Remove(i));
                }
            });
            let mut name = text(&row["lora"]).to_owned();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut name)
                        .desired_width(f32::INFINITY)
                        .hint_text("相对路径或文件名"),
                )
                .changed()
            {
                row["lora"] = json!(name);
            }
            if on && name.trim().is_empty() {
                ui.colored_label(egui::Color32::LIGHT_YELLOW, "请填写文件名或禁用此行");
            }
            ui.horizontal_wrapped(|ui| {
                weight(ui, if dual { "模型" } else { "权重" }, row, "strength");
                if dual {
                    weight(ui, "CLIP", row, "strengthTwo");
                }
            });
        });
    }
    if let Some(change) = change {
        layout.apply(n, change);
    }
}
