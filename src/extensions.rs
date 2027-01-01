//! 插件的控件协议。LiteGraph 保存数组时可能夹带版本标志或只读预览。
//! 画布、属性面板和 API 编译必须共用原始序号，隐藏行也不能挪动后续值。
use crate::graph::{list, text};
use egui::Ui;
use serde_json::{Value as V, json};

pub(crate) mod list_edit;
pub(crate) mod power_lora;

pub const LOADER: &str = "Lora Loader (LoraManager)";
pub const STACKER: &str = "Lora Stacker (LoraManager)";
pub const COMBINER: &str = "Lora Stack Combiner (LoraManager)";

/// Stacker 和 Loader 共用有序列表、文本、权重及隐藏元数据，只有端口不同。
pub fn lora_list(class: &str) -> bool {
    matches!(class, LOADER | STACKER)
}

pub const TRIGGER: &str = "TriggerWord Toggle (LoraManager)";
pub const PROMPTS: &str = "easy promptList";
pub const SHOW: &str = "ShowText|pysssss";

/// 一项可以是纯文本，或由 ShowText.notify 保存的一项运行结果。
pub(crate) fn display_item(v: &V) -> Option<&str> {
    match v {
        V::Array(items) if items.len() == 1 => items[0].as_str(),
        _ => v.as_str(),
    }
}

/// ShowText 的工作流文件常存一条字符串，PNG 内嵌画布也会保留上次运行的
/// 单元素列表。只在读出唯一文本时拆掉这一层，不拼接批次或修改工作流本身。
/// 具名副本即使采用另一种包装，正文也须逐字节相同。
pub(crate) fn single_display(node: &V) -> Option<&str> {
    let [value] = list(&node["widgets_values"]) else {
        return None;
    };
    let body = display_item(value)?;
    if node["type"] != SHOW || body.trim().is_empty() {
        return None;
    }
    let named = &node["widgets_values_named"];
    if !named.is_null() {
        let fields = named.as_object()?;
        for (key, value) in fields {
            if key.starts_with("text_") && (key != "text_0" || display_item(value) != Some(body)) {
                return None;
            }
        }
    }
    Some(body)
}
const META: &str = "__lm_autocomplete_meta_text";

/// 插件保存的 ID 顺序优先。早期版本没有隐藏的自动补全信息；禁止硬编码
/// 三个下标来读写旧文件。orinalMessage 是实际插件协议中的拼写。
pub fn keys(node: &V) -> Option<Vec<String>> {
    let values = node["widgets_values"].as_array()?;
    let class = text(&node["type"]);
    if class.ends_with("(LoraManager)") {
        let ids = list(&node["properties"]["__lm_widget_ids"]);
        if !ids.is_empty() && ids.len() == values.len() && ids.iter().all(|v| !text(v).is_empty()) {
            return Some(ids.iter().map(|v| text(v).to_owned()).collect());
        }
    }
    let names: &[&str] = match class {
        LOADER | STACKER if values.first().is_some_and(V::is_object) => &[META, "text", "loras"],
        LOADER | STACKER => &["text", "loras"],
        TRIGGER => &[
            "group_mode",
            "default_active",
            "allow_strength_adjustment",
            "toggle_trigger_words",
            "orinalMessage",
        ],
        PROMPTS => &["prompt_1", "prompt_2", "prompt_3", "prompt_4", "prompt_5"],
        SHOW => &[],
        _ => return None,
    };
    Some(names.iter().map(|k| (*k).into()).collect())
}

pub fn hidden(name: &str) -> bool {
    name.starts_with("__lm_autocomplete_meta_") || matches!(name, "orinalMessage" | "videopreview")
}

/// 仅初始化新节点，不在读取用户文档时插入或重排端口。
pub fn initialize(n: &mut V) {
    let mut extra: Vec<V> = vec![];
    match text(&n["type"]) {
        LOADER | STACKER => {
            n["widgets_values"] = json!([{"version":1,"textWidgetName":"text"},"",[]]);
            n["properties"]["__lm_widget_ids"] = json!([META, "text", "loras"]);
            n["size"] = json!([380, 330]);
            extra = vec![
                json!(["text", "AUTOCOMPLETE_TEXT_LORAS"]),
                json!(["loras", "LORAS"]),
            ];
            if n["type"] == LOADER {
                extra.push(json!(["clip", "CLIP"]));
            }
            extra.push(json!(["lora_stack", "LORA_STACK"]));
        }
        TRIGGER => {
            if let Some(v) = n["widgets_values"].as_array_mut()
                && v.len() == 3
            {
                v.extend([json!([]), json!("")]);
            }
            n["size"] = json!([330, 275]);
            extra.push(json!(["trigger_words", "STRING"]));
        }
        PROMPTS => n["size"] = json!([448, 504]),
        "TextToList" => n["size"] = json!([390, 310]),
        _ => return,
    }
    let loader = lora_list(text(&n["type"]));
    let ports = n["inputs"].as_array_mut().unwrap();
    for p in extra {
        let name = text(&p[0]);
        if !ports.iter().any(|i| i["name"] == name) {
            ports.push(json!({"name":name,"type":p[1],"link":null,"shape":7}));
        }
    }
    if loader {
        for p in ports {
            if matches!(text(&p["name"]), "text" | "loras") {
                p["widget"] = json!({"name":p["name"]});
            }
        }
    }
}

/// 列表值与图连线都以数组保存。只有常量才加包装，连线在调用方单独生成。
pub fn literal(v: V) -> V {
    if v.is_array() {
        json!({"__value__":v})
    } else {
        v
    }
}

/// 执行图里的触发词已经包过一层权重，画布里仍需存未包装文本。
/// 仅剥掉本客户端会生成的确切后缀，避免普通括号或用户原有内层权重丢失。
pub fn restore_literal(class: &str, field: &str, mut value: V) -> V {
    if class == TRIGGER && field == "toggle_trigger_words" {
        for tag in value.as_array_mut().into_iter().flatten() {
            if let Some(strength) = tag["strength"].as_f64()
                && let Some(word) = tag["text"]
                    .as_str()
                    .and_then(|w| w.strip_prefix('('))
                    .and_then(|w| w.strip_suffix(&format!(":{strength:.2})")))
            {
                tag["text"] = json!(word);
            }
        }
    }
    value
}

pub fn serialize(class: &str, k: &str, mut v: V) -> V {
    if class == TRIGGER && k == "toggle_trigger_words" {
        for tag in v.as_array_mut().into_iter().flatten() {
            if let Some(weight) = tag["strength"].as_f64()
                && let Some(word) = tag["text"].as_str()
            {
                tag["text"] = json!(format!("({word}:{weight:.2})"));
            }
        }
    }
    literal(v)
}

/// 同一字段在不同版本以及同一工作流中都可能是数字或十进制字符串。
pub fn number(v: &V) -> Option<f64> {
    v.as_f64()
        .or_else(|| text(v).parse().ok())
        .filter(|n: &f64| n.is_finite())
}

fn index(keys: &[String], key: &str) -> Option<usize> {
    keys.iter().position(|k| k == key)
}
pub fn rows<'a>(v: &'a V, keys: &[String]) -> &'a [V] {
    index(keys, "loras").map_or(&[], |i| list(&v[i]))
}

/// 只识别完整的 LoRA 标签。未完成的键入不应立刻删除已配置的列表。
pub(crate) fn tags(s: &str) -> Vec<(std::ops::Range<usize>, V)> {
    s.match_indices("<lora:")
        .filter_map(|(start, _)| {
            let body = &s[start + 6..];
            let end = body.find('>')?;
            let mut parts = body[..end].split(':');
            let name = parts.next()?;
            let strength = parts.next()?.parse::<f64>().ok()?;
            let clip = parts.next().map(str::parse::<f64>).transpose().ok()?;
            if name.trim().is_empty()
                || name.contains('<')
                || parts.next().is_some()
                || !strength.is_finite()
                || clip.is_some_and(|f| !f.is_finite())
            {
                return None;
            }
            Some((
                start..start + 7 + end,
                json!({"name":name,"strength":strength,"clipStrength":clip.unwrap_or(strength),
            "expanded":clip.is_some(),"active":true,"selected":false,"locked":false}),
            ))
        })
        .collect()
}

/// 文本明确应用后才更新列表。相同名称保留禁用、锁定和未知插件字段。
fn from_text(v: &mut V, t: usize, l: usize, s: &str) -> bool {
    let parsed = tags(s);
    if parsed.len() != s.matches("<lora:").count() {
        return false;
    }
    // 用户可以在列表中拖动调整加载顺序，而原标签顺序保持不变。
    // 仅在末尾追加时，沿用已有列表，保留权重字符串精度、禁用行和插件字段。
    // 旧列表与原标签必须逐名对应，显式删除或改权重仍走下方完整解析。
    let old_text = text(&v[t]);
    let old_rows = list(&v[l]);
    let old_count = old_rows.len();
    let mut next = vec![];
    let mut used = std::collections::HashSet::new();
    // 仅有结构化列表而原标签为空的旧文档，第一次输入是完整覆盖，
    // 即便名称相同也需要解析用户给出的独立 CLIP 权重。
    if old_count > 0
        && s.starts_with(old_text)
        && parsed.len() > old_count
        && parsed[old_count - 1].0.end <= old_text.len()
        && parsed[old_count].0.start >= old_text.len()
    {
        let existing: std::collections::HashSet<_> =
            old_rows.iter().map(|r| text(&r["name"])).collect();
        let prefix: std::collections::HashSet<_> = parsed[..old_count]
            .iter()
            .map(|(_, r)| text(&r["name"]))
            .collect();
        if existing.len() == old_count && existing == prefix {
            next.extend_from_slice(old_rows);
            used.extend(existing.into_iter().map(str::to_owned));
        }
    }
    for (_, mut row) in parsed.into_iter().skip(next.len()) {
        let name = text(&row["name"]).to_owned();
        if !used.insert(name) {
            return false;
        }
        if let Some(old) = list(&v[l]).iter().find(|x| x["name"] == row["name"]) {
            let mut merged = old.clone();
            for k in ["strength", "clipStrength", "expanded"] {
                merged[k] = row[k].clone();
            }
            row = merged;
        }
        next.push(row);
    }
    v[t] = json!(s);
    v[l] = V::Array(next);
    true
}

/// 明确保存的折叠状态优先。旧版没有 expanded，按两个权重是否相等恢复。
pub fn split_weight(row: &V) -> bool {
    row["expanded"].as_bool().unwrap_or_else(|| {
        number(&row["clipStrength"]).is_some_and(|clip| Some(clip) != number(&row["strength"]))
    })
}

#[derive(Clone, Copy)]
pub enum Weight {
    Model(f64),
    Clip(f64),
    Expand,
}

/// 面板和画布使用同一个标签写回入口，保留相邻标签的原始数值精度、顺序和分隔符。
fn replace_weight(source: &str, rows: &[V], row: &V) -> anyhow::Result<String> {
    use anyhow::{Context, ensure};
    let name = row["name"].as_str().context("缺少模型名")?;
    let parsed = tags(source);
    ensure!(
        parsed.len() == source.matches("<lora:").count(),
        "请先修复未完成的 LoRA 标签"
    );
    let mut matches = parsed.iter().filter(|(_, tag)| tag["name"] == name);
    let (range, _) = matches.next().context("请先同步 LoRA 标签与列表")?;
    ensure!(
        matches.next().is_none() && rows.iter().filter(|r| r["name"] == name).count() == 1,
        "存在重名 LoRA，请先在列表中区分"
    );
    let weight = number(&row["strength"]).context("模型权重越界")?;
    let replacement = if split_weight(row) {
        let clip = number(&row["clipStrength"]).context("CLIP 权重越界")?;
        format!("<lora:{name}:{weight}:{clip}>")
    } else {
        format!("<lora:{name}:{weight}>")
    };
    let mut updated = source.to_owned();
    updated.replace_range(range.clone(), &replacement);
    Ok(updated)
}

impl Weight {
    /// 列表可能已被拖动排序。仅按唯一名称替换目标标签，不能按下标重排整段提示词。
    /// 先完成所有检查再提交两个字段，失败时保留草稿和所有插件元数据。
    pub fn apply(self, node: &mut V, i: usize) -> anyhow::Result<()> {
        use anyhow::{Context, ensure};
        ensure!(lora_list(text(&node["type"])), "LoRA 节点已变化");
        let keys = keys(node).context("无法识别 LoRA 结构")?;
        let t = index(&keys, "text").context("缺少标签控件")?;
        let l = index(&keys, "loras").context("缺少列表控件")?;
        let values = &node["widgets_values"];
        for key in ["text", "loras"] {
            ensure!(
                crate::controls::local(node, &keys, values, key).is_some(),
                "LoRA 参数由上游提供"
            );
        }
        let source = values[t].as_str().context("无法读取 LoRA 标签")?;
        let rows = values[l].as_array().context("无法读取 LoRA 列表")?;
        let mut row = rows.get(i).context("LoRA 条目已变化")?.clone();
        let model = number(&row["strength"]).context("无法识别模型权重")?;
        let clip = if row["clipStrength"].is_null() {
            model
        } else {
            number(&row["clipStrength"]).context("无法识别 CLIP 权重")?
        };
        let split = split_weight(&row);
        match self {
            Self::Expand => {
                row["expanded"] = json!(!split);
                if split || row["clipStrength"].is_null() {
                    row["clipStrength"] = row["strength"].clone();
                }
            }
            Self::Model(step) => {
                row["strength"] = json!(format!("{:.2}", model + step));
                // 上游只为显式折叠的行同步，旧版未保存标记的条目独立调整。
                if row["expanded"] == false {
                    row["clipStrength"] = row["strength"].clone();
                }
            }
            Self::Clip(step) => {
                ensure!(split, "请先展开 CLIP 权重");
                row["clipStrength"] = json!(format!("{:.2}", clip + step));
            }
        }
        let updated = replace_weight(source, rows, &row)?;
        node["widgets_values"][t] = json!(updated);
        node["widgets_values"][l][i] = row;
        Ok(())
    }
}

/// 结构化编辑只替换标签，保留标签间的引导文字和分隔符。禁用行仍保留
/// 标签，实际加载由后端读取 active 判定；删掉标签会使原版重开时丢失该行。
fn from_rows(v: &mut V, t: usize, l: usize) {
    let s = text(&v[t]);
    let mut new = String::new();
    let mut cursor = 0;
    let mut rows = list(&v[l]).iter().filter_map(|r| {
        let name = r["name"].as_str()?;
        let weight = number(&r["strength"])?;
        let clip = number(&r["clipStrength"]).unwrap_or(weight);
        Some(if r["expanded"] == true || clip != weight {
            format!("<lora:{name}:{weight}:{clip}>")
        } else {
            format!("<lora:{name}:{weight}>")
        })
    });
    for (range, _) in tags(s) {
        new.push_str(&s[cursor..range.start]);
        if let Some(tag) = rows.next() {
            new.push_str(&tag);
        }
        cursor = range.end;
    }
    new.push_str(&s[cursor..]);
    for tag in rows {
        if !new.is_empty() && !new.ends_with(char::is_whitespace) {
            new.push(' ');
        }
        new.push_str(&tag);
    }
    v[t] = json!(new);
}

/// 从模型库追加时保留 prompt 中标签以外的文字、版本信息和已有行的扩展属性。
/// 对无法完整回写的结构拒绝编辑，以免重开时加载器静默丢失原来的选择。
pub fn append_lora(n: &mut V, name: &str) -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    let keys = keys(n).context("未知 LoRA 结构")?;
    let t = index(&keys, "text").context("缺少标签控件")?;
    let l = index(&keys, "loras").context("缺少列表控件")?;
    let v = &mut n["widgets_values"];
    ensure!(
        !name.trim().is_empty() && !name.contains(['<', '>', ':']) && v[t].is_string(),
        "模型名无法转换为标签"
    );
    let rows = v[l].as_array_mut().context("无法解析 LoRA 列表")?;
    ensure!(
        rows.iter()
            .all(|r| r["name"].is_string() && number(&r["strength"]).is_some()),
        "无法识别已有 LoRA 条目"
    );
    ensure!(
        !rows
            .iter()
            .any(|r| text(&r["name"]).rsplit(['/', '\\']).next() == name.rsplit('/').next()),
        "LoRA 已在列表中"
    );
    rows.push(json!({"name":name,"strength":1.0,"clipStrength":1.0,"expanded":false,"active":true,"selected":false,"locked":false}));
    // 单纯追加不必重排已有标签或舍入权重字符串。
    let s = text(&v[t]);
    let separator = if s.is_empty() || s.ends_with(char::is_whitespace) {
        ""
    } else {
        " "
    };
    v[t] = json!(format!("{s}{separator}<lora:{name}:1>"));
    Ok(())
}

/// 启用状态只影响列表。操作无效或原文件结构不匹配时不写文档。
pub fn toggle(node: &mut V, i: usize) -> bool {
    let Some(keys) = keys(node) else { return false };
    let Some(l) = index(&keys, "loras") else {
        return false;
    };
    let Some(r) = node["widgets_values"][l].get_mut(i) else {
        return false;
    };
    if !r.is_object() {
        return false;
    }
    r["active"] = json!(r["active"] != true);
    true
}

fn weight(ui: &mut Ui, label: &str, v: &mut V) -> bool {
    let mut x = number(v).unwrap_or(1.);
    if ui
        .add(
            egui::DragValue::new(&mut x)
                .prefix(label)
                .speed(0.01)
                .max_decimals(4),
        )
        .changed()
    {
        *v = if v.is_string() {
            json!(x.to_string())
        } else {
            json!(x)
        };
        true
    } else {
        false
    }
}

/// 与属性面板和画布弹窗共用，使用显式应用避免输入法组合过程中清空 LoRA。
pub(crate) fn editor(
    ui: &mut Ui,
    v: &mut V,
    keys: &[String],
    completion: &mut crate::models::completion::Completion,
    catalog: &V,
    connected: bool,
) {
    let (Some(t), Some(l)) = (index(keys, "text"), index(keys, "loras")) else {
        return;
    };
    if !v[t].is_string()
        || !v[l].is_array()
        || list(&v[l])
            .iter()
            .any(|r| !r["name"].is_string() || number(&r["strength"]).is_none())
    {
        ui.label("未知 LoRA 格式，保留原始字段");
        return;
    }
    crate::canvas::lora::sensitivity(ui);
    let id = ui.scope_id().with(("lora-syntax", text(&v[t])));
    let mut draft = ui
        .data(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| text(&v[t]).to_owned());
    let changed = completion.edit(ui, &mut draft, catalog, connected, id);
    if changed {
        ui.data_mut(|d| d.insert_temp(id, draft.clone()));
    }
    let dirty = draft != text(&v[t]);
    if dirty {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!completion.waiting(id), egui::Button::new("应用标签"))
                .clicked()
            {
                completion.cancel(id);
                if from_text(v, t, l, &draft) {
                    ui.data_mut(|d| d.remove::<String>(id));
                } else {
                    ui.colored_label(egui::Color32::ORANGE, "标签格式错误或名称重复");
                }
            }
            if ui.button("取消编辑").clicked() {
                completion.cancel(id);
                ui.data_mut(|d| d.remove::<String>(id));
            }
        });
        ui.weak("应用前仍使用下方列表");
    }
    let mut rewrite = false;
    let mut edits = Vec::new();
    ui.add_enabled_ui(!dirty, |ui| {
        let rows = v[l].as_array_mut().unwrap();
        let mut remove = None;
        let mut swap = None;
        let count = rows.len();
        for (i, r) in rows.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.separator();
                let mut active = r["active"] == true;
                if ui.checkbox(&mut active, text(&r["name"])).changed() {
                    r["active"] = json!(active);
                }
                // 只复制当前控件的两个数值，避免每帧克隆完整的 LoRA 元数据。
                let mut model = r["strength"].clone();
                let mut clip = r["clipStrength"].clone();
                let mut split = split_weight(r);
                ui.horizontal_wrapped(|ui| {
                    let mut changed = weight(ui, "模型 ", &mut model);
                    if changed && !split {
                        clip = model.clone();
                    }
                    let toggle = ui.toggle_value(&mut split, "独立 CLIP").changed();
                    if toggle {
                        clip = model.clone();
                    }
                    if split {
                        changed |= weight(ui, "CLIP ", &mut clip);
                    }
                    if changed || toggle {
                        let mut next = r.clone();
                        next["strength"] = model;
                        next["clipStrength"] = clip;
                        if toggle {
                            next["expanded"] = json!(split);
                        }
                        edits.push((i, next));
                    }
                });
                ui.horizontal(|ui| {
                    if ui.add_enabled(i > 0, egui::Button::new("上移")).clicked() {
                        swap = Some((i, i - 1));
                    }
                    if ui
                        .add_enabled(i + 1 < count, egui::Button::new("下移"))
                        .clicked()
                    {
                        swap = Some((i, i + 1));
                    }
                    if ui.button("移除").clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            rows.remove(i);
            rewrite = true;
        }
        if let Some((a, b)) = swap {
            // 加载顺序由数组决定。原版文本同步按名称查找，不跟随行的移动。
            rows.swap(a, b);
        }
        let add_id = ui.scope_id().with("add");
        let mut name = ui
            .data(|d| d.get_temp::<String>(add_id))
            .unwrap_or_default();
        ui.horizontal(|ui| {
            let field = egui::TextEdit::singleline(&mut name)
                .desired_width((ui.available_width() - 70.).max(64.))
                .hint_text("LoRA 名称");
            if ui.add(field).changed() {
                ui.data_mut(|d| d.insert_temp(add_id, name.clone()));
            }
            let name = name.trim();
            let valid = !name.is_empty()
                && !name.contains(['<', '>', ':'])
                && !rows.iter().any(|r| r["name"] == name);
            if ui.add_enabled(valid, egui::Button::new("添加")).clicked() {
                rows.push(json!({
                "name":name,"strength":1.0,"clipStrength":1.0,"expanded":false,
                "active":true,"selected":false,"locked":false
                }));
                ui.data_mut(|d| d.remove::<String>(add_id));
                rewrite = true;
            }
        });
    });
    if rewrite {
        from_rows(v, t, l);
    } else {
        for (i, next) in edits {
            match replace_weight(text(&v[t]), list(&v[l]), &next) {
                Ok(updated) => {
                    v[t] = json!(updated);
                    v[l][i] = next;
                }
                Err(e) => {
                    ui.colored_label(egui::Color32::ORANGE, e.to_string());
                }
            }
        }
    }
}

/// 触发词本身可能是一组带 items 的词。仅在用户点击时写 active，
/// 在导出执行图时才将权重嵌入文本，反复保存不会叠加括号。
pub fn trigger_editor(ui: &mut Ui, v: &mut V, keys: &[String]) {
    let Some(i) = index(keys, "toggle_trigger_words") else {
        return;
    };
    let strength = index(keys, "allow_strength_adjustment").is_some_and(|k| v[k] == true);
    if strength {
        crate::canvas::triggers::sensitivity(ui);
    }
    let Some(tags) = v[i].as_array_mut() else {
        ui.label("无法识别触发词列表");
        return;
    };
    if tags.is_empty() {
        ui.weak("尚无已缓存的触发词。连接的输入仍会传给后端。");
    }
    for (row, tag) in tags.iter_mut().enumerate() {
        let Some(name) = tag["text"].as_str().map(str::to_owned) else {
            continue;
        };
        ui.push_id(row, |ui| {
            let mut enabled = tag["active"] == true;
            if ui.checkbox(&mut enabled, name).changed() {
                tag["active"] = json!(enabled);
            }
            if strength {
                let mut value = number(&tag["strength"]).unwrap_or(1.);
                if ui
                    .add(
                        egui::DragValue::new(&mut value)
                            .prefix("强度 ")
                            .speed(0.01)
                            .max_decimals(2),
                    )
                    .changed()
                {
                    tag["strength"] = json!(value);
                }
            }
            if let Some(children) = tag.get_mut("items").and_then(V::as_array_mut) {
                ui.indent("items", |ui| {
                    ui.add_enabled_ui(enabled, |ui| {
                        for child in children {
                            if let Some(label) = child["text"].as_str() {
                                let mut on = child["active"] == true;
                                if ui.checkbox(&mut on, label).changed() {
                                    child["active"] = json!(on);
                                }
                            }
                        }
                    })
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_and_current_layouts() {
        let old = json!({"type":LOADER,"widgets_values":["<lora:unit:1>",[{"name":"unit"}]]});
        assert_eq!(keys(&old).unwrap(), ["text", "loras"]);
        let n = json!({"type":LOADER,"properties":{"__lm_widget_ids":["loras",META,"text"]},"widgets_values":[[],{},""]});
        assert_eq!(keys(&n).unwrap(), ["loras", META, "text"]);
        let other =
            json!({"type":LOADER,"widgets_values":[{"version":1,"textWidgetName":"text"},"",[]]});
        assert_eq!(keys(&other).unwrap(), [META, "text", "loras"]);
    }

    #[test]
    fn lora_completion_preserves_loaded_order() {
        let mut v = json!(["<lora:a:1> <lora:b:0.7>",[
            {"name":"b","strength":"0.700","locked":true,"ext":{"n":42}},
            {"name":"a","strength":1,"active":false}
        ]]);
        let old = v[1].clone();
        assert!(from_text(
            &mut v,
            0,
            1,
            "<lora:a:1> <lora:b:0.7>, <lora:c:1>,"
        ));
        assert_eq!(&list(&v[1])[..2], list(&old));
        assert_eq!(v[1][2]["name"], "c");
        let old = v.clone();
        assert!(!from_text(
            &mut v,
            0,
            1,
            "<lora:a:1> <lora:b:0.7>, <lora:c:1>, <lora:b:2>"
        ));
        assert_eq!(v, old);
    }

    #[test]
    fn lora_text_roundtrip_and_invalid_drafts() {
        let mut v =
            json!(["",[{"name":"校准","strength":"1.00","active":false,"locked":true,"extra":43}]]);
        assert!(from_text(
            &mut v,
            0,
            1,
            "前缀 <lora:校准:-0.4:0.2>, <lora:新模型:1> 结尾"
        ));
        assert_eq!(v[1][0]["extra"], 43);
        assert_eq!(v[1][0]["active"], false);
        assert_eq!(v[1][0]["locked"], true);
        assert_eq!(v[1][0]["clipStrength"], 0.2);
        v[1][1]["strength"] = json!("0.50");
        v[1][1]["clipStrength"] = json!("0.50");
        from_rows(&mut v, 0, 1);
        assert_eq!(v[0], "前缀 <lora:校准:-0.4:0.2>, <lora:新模型:0.5> 结尾");
        let before = v.clone();
        for invalid in ["<lora:未完成", "<lora:a:1><lora:a:1>", "<lora:bad:NaN>"] {
            assert!(!from_text(&mut v, 0, 1, invalid));
            assert_eq!(v, before);
        }
    }

    #[test]
    fn only_literal_arrays_are_wrapped() {
        let tags = json!([{"strength":0.25,"text":"x","items":[{"text":"a"}]}]);
        let v = serialize(TRIGGER, "toggle_trigger_words", tags.clone());
        assert_eq!(v["__value__"][0]["text"], "(x:0.25)");
        assert_eq!(v["__value__"][0]["items"], tags[0]["items"]);
        assert_eq!(tags[0]["text"], "x");
        assert_eq!(literal(json!(["12", 0])), json!({"__value__":["12",0]}));
    }

    #[test]
    fn lora_weight_guard_and_negative() -> anyhow::Result<()> {
        let mut n = json!({"type":STACKER,"widgets_values":["前 <lora:蓝:0> 后",[{"name":"蓝","expanded":false,"strength":0,"clipStrength":0,"custom":4}]]});
        Weight::Model(-0.05).apply(&mut n, 0)?;
        assert_eq!(n["widgets_values"][0], "前 <lora:蓝:-0.05> 后");
        assert_eq!(n["widgets_values"][1][0]["custom"], 4);
        assert_eq!(n["widgets_values"][1][0]["clipStrength"], "-0.05");
        for t in [
            "<lora:蓝:1> <lora:蓝:2>",
            "<lora:蓝:1><lora:",
            "<lora:紫:1>",
        ] {
            let mut draft = n.clone();
            draft["widgets_values"][0] = json!(t);
            let original = draft.clone();
            assert!(Weight::Model(0.05).apply(&mut draft, 0).is_err());
            assert_eq!(draft, original);
        }
        n["inputs"] = json!([{"name":"text","link":1}]);
        assert!(Weight::Model(0.05).apply(&mut n, 0).is_err());
        Ok(())
    }

    /// 每条权重均从独立内存副本开始。日志仅输出数量，不保存文件名、提示词或模型名。
    #[test]
    fn lora_weight_local_workflows() -> anyhow::Result<()> {
        use crate::graph::{load, subgraphs};
        let Some(dir) = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS") else {
            return Ok(());
        };
        let (mut files, mut nodes, mut reordered, mut checked) = (0, 0, 0, 0);
        for item in std::fs::read_dir(dir)? {
            let path = item?.path();
            if !path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let doc = load(&path)?;
            let count = nodes;
            for n in std::iter::once(&doc)
                .chain(subgraphs(&doc))
                .flat_map(|g| list(&g["nodes"]))
                .filter(|n| lora_list(text(&n["type"])))
            {
                let keys = keys(n).unwrap();
                let t = index(&keys, "text").unwrap();
                let l = index(&keys, "loras").unwrap();
                let v = &n["widgets_values"];
                let source = text(&v[t]);
                let parsed = tags(source);
                let entries = list(&v[l]);
                nodes += 1;
                reordered += usize::from(
                    entries
                        .iter()
                        .zip(&parsed)
                        .any(|(a, (_, b))| a["name"] != b["name"]),
                );
                // 整组比例、排序和总开关在同一内存副本中连续执行。验证调整后仍保留
                // 原本可能不同的文本顺序，以及每个模型的禁用、锁定和未知插件字段。
                if !entries.is_empty() {
                    use list_edit::Edit;
                    let mut copy = n.clone();
                    Edit::Scale(200.).apply(&mut copy)?;
                    let scaled = tags(text(&copy["widgets_values"][t]));
                    assert_eq!(scaled.len(), parsed.len());
                    for ((_, prev), (_, next)) in parsed.iter().zip(&scaled) {
                        assert!(prev["name"] == next["name"]);
                        let entry = list(&copy["widgets_values"][l])
                            .iter()
                            .find(|r| r["name"] == next["name"])
                            .unwrap();
                        assert!(number(&entry["strength"]) == number(&next["strength"]));
                        assert!(number(&entry["clipStrength"]) == number(&next["clipStrength"]));
                    }
                    let saved_text = copy["widgets_values"][t].clone();
                    Edit::Move {
                        row: 0,
                        before: entries.len(),
                    }
                    .apply(&mut copy)?;
                    assert!(
                        copy["widgets_values"][l][entries.len() - 1]["name"] == entries[0]["name"]
                    );
                    let scaled_rows = copy["widgets_values"][l].clone();
                    Edit::ToggleAll.apply(&mut copy)?;
                    let target = list(&scaled_rows).iter().any(|r| r["active"] != true);
                    for (i, entry) in list(&scaled_rows).iter().enumerate() {
                        let mut expected = entry.clone();
                        expected["active"] = json!(target);
                        assert!(copy["widgets_values"][l][i] == expected);
                    }
                    assert!(saved_text == copy["widgets_values"][t]);
                }
                for (i, entry) in entries.iter().enumerate() {
                    let mut copy = n.clone();
                    Weight::Model(0.05).apply(&mut copy, i)?;
                    crate::prompt::sync_fields(&mut copy, &keys);
                    let edited = &copy["widgets_values"];
                    if copy["widgets_values_named"].is_object() {
                        assert!(copy["widgets_values_named"]["loras"] == edited[l]);
                        assert!(copy["widgets_values_named"]["text"] == edited[t]);
                    }
                    let updated = text(&edited[t]);
                    let after = tags(updated);
                    let j = parsed
                        .iter()
                        .position(|(_, tag)| tag["name"] == entry["name"])
                        .unwrap();
                    assert_eq!(parsed.len(), after.len());
                    assert!(after[j].1["name"] == entry["name"]);
                    assert!(number(&after[j].1["strength"]) == number(&edited[l][i]["strength"]));
                    assert!(source[..parsed[j].0.start] == updated[..after[j].0.start]);
                    assert!(source[parsed[j].0.end..] == updated[after[j].0.end..]);
                    assert!(
                        entries
                            .iter()
                            .enumerate()
                            .all(|(k, r)| k == i || *r == edited[l][k])
                    );
                    checked += 1;
                }
            }
            files += usize::from(nodes > count);
        }
        println!(
            "lora_weight_local files={files} nodes={nodes} reordered={reordered} rows={checked}"
        );
        Ok(())
    }
}
