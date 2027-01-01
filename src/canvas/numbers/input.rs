//! 画布参数弹窗和属性面板共用的数值框。草稿只保存在 egui 中，
//! 写入工作流的始终是 JSON 数字，公式不会进入提示词、执行图或插件。

use super::{
    Rule, V,
    arithmetic::{Value, calculate},
    half_up, snap_float, snap_int,
};
use egui::Ui;
use serde_json::json;

fn integer(n: i128) -> Option<V> {
    if n < 0 {
        Some(json!(i64::try_from(n).ok()?))
    } else {
        Some(json!(u64::try_from(n).ok()?))
    }
}

/// 原有 JSON 数字输入保留精度与即时写回行为。返回的标记仅用于显示算式预览。
fn parse(raw: &str, spec: &V) -> Option<(V, bool)> {
    if let Ok(n) = serde_json::from_str::<serde_json::Number>(raw) {
        // 整数超出 JSON 的 i64/u64 范围后，serde_json 可能悄悄改用浮点。
        if n.is_f64() && !raw.contains(['.', 'e', 'E']) && n.as_f64()? != 0. {
            return None;
        }
        return Some((V::Number(n), false));
    }

    let result = calculate(raw)?;
    // 声明解析只取类型与范围。输入中的临时小数不能让 INT 丢失步长信息。
    let value = match Rule::read(&json!(0), spec) {
        Some(Rule::Integer { min, max, step, .. }) => {
            let number = match result {
                Value::Int(x) => x,
                Value::Real(x) if x.abs() < 9_007_199_254_740_992. => {
                    // 偶数步长的分界恰在整数上，奇数步长则在半整数上。
                    // 先按该分界去掉小数，再用整数做相对最小值的步进，避免两次取整。
                    (if step % 2 == 0 { x.floor() } else { half_up(x) }) as i128
                }
                Value::Real(_) => return None,
            };
            integer(snap_int(number, min, max, step))?
        }
        Some(Rule::Float {
            min,
            max,
            round,
            digits,
            ..
        }) => {
            json!(snap_float(result.float()?, min, max, round, digits)?)
        }
        // 离线缺少目录时保留算式的结果类型，不猜测节点的上下限或步长。
        None if spec.is_null() => match result {
            Value::Int(x) => integer(x)?,
            Value::Real(x) => json!(x),
        },
        _ => return None,
    };
    Some((value, true))
}

pub(crate) fn edit(ui: &mut Ui, value: &mut V, spec: &V) {
    if ["disabled", "read_only", "hidden", "forceInput"]
        .iter()
        .any(|k| spec[1][*k] == true)
    {
        ui.weak(value.to_string());
        return;
    }
    // 与 app::params 的焦点判定共用作用域，搜索、分组折叠或切换标签不会串框。
    let id = ui.scope_id().with("numeric");
    let edit_id = id.with("edit");
    let mut draft = ui
        .data_mut(|d| d.get_temp::<String>(id))
        .filter(|_| ui.memory(|m| m.has_focus(edit_id)))
        .unwrap_or_else(|| value.to_string());
    let response = ui
        .add(egui::TextEdit::singleline(&mut draft).id(edit_id))
        .on_hover_text("输入数字或算式，例如 (1024 + 512) / 2。支持 + - * / % 和括号。");
    if response.changed() || response.has_focus() {
        match parse(&draft, spec) {
            Some((next, expression)) => {
                if response.changed() {
                    *value = next.clone();
                }
                if expression && response.has_focus() {
                    ui.weak(format!("= {next}"));
                }
            }
            None if response.has_focus() => {
                ui.weak("未写入，请检查输入、范围和除数");
            }
            None => {}
        }
    }
    if response.lost_focus() {
        ui.data_mut(|d| d.remove::<String>(id));
    } else if response.changed() {
        ui.data_mut(|d| d.insert_temp(id, draft));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_expression_applies_widget_rules() {
        let int = json!(["INT", {"min":-3, "max":97, "step":4}]);
        assert_eq!(parse("8/3", &int), Some((json!(1), true)));
        assert_eq!(parse("6/2", &int), Some((json!(5), true)));
        assert_eq!(parse("1-100", &int), Some((json!(-3), true)));
        assert_eq!(parse("100*8", &int), Some((json!(97), true)));
        let odd = json!(["INT", {"min":-6, "max":6, "step":3}]);
        assert_eq!(parse("-3/2", &odd), Some((json!(0), true)));
        assert_eq!(parse("1.49 + 0", &odd), Some((json!(0), true)));
        let float = json!(["FLOAT", {"min":0, "max":1, "step":0.01}]);
        assert_eq!(parse("1/3", &float), Some((json!(0.33), true)));
        assert_eq!(parse("1+8", &float), Some((json!(1.), true)));
        assert_eq!(parse("4/0", &float), None);
        assert_eq!(parse("4/2", &V::Null), Some((json!(2), true)));
        assert_eq!(parse("3/2", &V::Null), Some((json!(1.5), true)));
    }

    #[test]
    fn numeric_expression_offline_fields_follow_step_without_overriding_catalog() {
        let node = json!({"type":"EmptyLatentImage"});
        let empty = V::Null;
        let offline = crate::controls::Specs::read(&node, &empty);
        assert_eq!(
            parse("512+4", offline.get(0, "width")),
            Some((json!(520), true))
        );
        let live = json!({"input":{"required":{"width":["INT",{"step":2}]}}});
        let online = crate::controls::Specs::read(&node, &live);
        assert_eq!(
            parse("512+4", online.get(0, "width")),
            Some((json!(516), true))
        );
        assert!(online.get(1, "height").is_null());
    }

    #[test]
    fn numeric_expression_literals_and_seed() {
        let seed = json!(["INT", {"min":0,"max":u64::MAX}]);
        assert_eq!(
            parse("18446744073709551615", &seed),
            Some((json!(u64::MAX), false))
        );
        assert_eq!(parse("18446744073709551616", &seed), None);
        assert_eq!(
            parse("18446744073709551614+1", &seed),
            Some((json!(u64::MAX), true))
        );
        assert_eq!(parse("1e-8", &V::Null), Some((json!(1e-8), false)));
        assert_eq!(parse("1+1", &json!(["INT", {"step":0}])), None);
    }

    #[test]
    fn numeric_expression_real_text_box_keeps_last_valid_number() {
        let ctx = egui::Context::default();
        let spec = json!(["INT", {"min":0,"max":4096}]);
        let mut value = json!(512);
        let mut tick = |events: Vec<egui::Event>| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let id = ui.scope_id().with("numeric").with("edit");
                    ui.memory_mut(|m| m.request_focus(id));
                    edit(ui, &mut value, &spec);
                },
            )
            .textures_delta
            .clear();
            value.clone()
        };
        let replace = |text: &str| {
            vec![
                egui::Event::Key {
                    key: egui::Key::A,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
                egui::Event::Paste(text.into()),
            ]
        };
        tick(vec![]);
        assert_eq!(tick(replace("(1024+512)/2")), 768);
        assert_eq!(tick(replace("9/0")), 768);
        assert_eq!(tick(replace("512")), 512);
    }
}
