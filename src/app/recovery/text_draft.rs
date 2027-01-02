//! 仅对已核实的三节点草稿提供本地接线试选。输入内容绑定文本节点，
//! 交换接线只改变端口映射，未确认的变化不会写回当前工作流。
use super::*;
use crate::graph::branch;

const SWITCH: &str = "CR Text Input Switch";

/// 缺少插件时原图会先报节点不存在，尚未走到无输出检查。只为整张空白接线图
/// 开放恢复入口，已安装但声明不匹配的同名插件仍走正常的编译报错。
pub(super) fn missing_switch(doc: &V, catalog: &V) -> bool {
    catalog.get(SWITCH).is_none()
        && list(&doc["nodes"]).len() == 3
        && list(&doc["links"]).is_empty()
        && list(&doc["nodes"]).iter().any(|n| n["type"] == SWITCH)
}

#[derive(Clone, PartialEq)]
pub(super) struct Draft {
    // 在修复索引或改写控件之前保留原件。重放用户选择前必须核对这份基线，
    // 否则改过的开关和正文会被副本的值覆盖，复核时根本看不到原件变化。
    original: std::sync::Arc<V>,
    ids: [String; 2],
    body: [String; 2],
    // 核对期间目录刷新时，不能悄悄切换开关实现。
    native: bool,
    reverse: bool,
    selected: usize,
}

impl Draft {
    /// 上下位置只用于首次建议顺序。保留输入框身份以便往返切换而不交换正文。
    fn source(&self, port: usize) -> usize {
        if self.reverse { 1 - port } else { port }
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, session: egui::Id) -> bool {
        let mut edited = false;
        ui.horizontal_wrapped(|ui| {
            if ui.button("互换接线").clicked() {
                self.reverse = !self.reverse;
                edited = true;
            }
            edited |= ui
                .selectable_value(&mut self.selected, 1, "输出 text1")
                .changed();
            edited |= ui
                .selectable_value(&mut self.selected, 2, "输出 text2")
                .changed();
        });
        for port in 0..2 {
            let i = self.source(port);
            ui.horizontal(|ui| {
                ui.label(format!("text{} ← #{}", port + 1, self.ids[i]));
                let width = ui.available_width();
                egui::ScrollArea::vertical()
                    .id_salt((session, "body", i))
                    .max_height(66.)
                    .show(ui, |ui| {
                        edited |= ui
                            .add(
                                egui::TextEdit::multiline(&mut self.body[i])
                                    .id_salt((session, i))
                                    .desired_rows(2)
                                    .desired_width(width)
                                    .hint_text(format!("填写文本 #{}", self.ids[i])),
                            )
                            .changed();
                    });
            });
        }
        // 只截断界面上的预览，两个输入的完整原文都保留到新标签。
        let i = self.source(self.selected - 1);
        let mut chars = self.body[i].chars();
        let mut preview: String = chars.by_ref().take(220).collect();
        if chars.next().is_some() {
            preview.push('…');
        } else if preview.is_empty() {
            preview.push_str("（空文本）");
        }
        ui.label(format!("本地预览 #{} · {preview}", self.ids[i]));
        edited
    }
}

/// 不按节点编号猜接线。只处理两个独立文本框加一个空开关的特定草稿。
/// 默认按画布从上到下映射并保留开关原值。用户可显式互换输入，始终预览 STRING。
pub(super) fn connect_copy(
    original: &V,
    doc: &mut V,
    catalog: &V,
    requested: Option<&Draft>,
) -> Result<(String, Draft)> {
    let nodes = list(&doc["nodes"]);
    ensure!(
        nodes.len() == 3 && list(&doc["links"]).is_empty() && subgraphs(doc).is_empty(),
        "请改用「为多个端口接上预览」自行选择"
    );
    let mut sources = Vec::new();
    let mut switch = None;
    for (i, n) in nodes.iter().enumerate() {
        ensure!(
            !matches!(n["mode"].as_i64(), Some(2 | 4))
                && n["outputs"][0]["type"] == "STRING"
                && n["outputs"][0]["name"] == "STRING",
            "文本端口或工作模式不匹配"
        );
        match text(&n["type"]) {
            "PrimitiveStringMultiline" => sources.push(i),
            SWITCH => switch = Some(i),
            _ => anyhow::bail!("未知的草稿结构，请手动选择预览端口"),
        }
    }
    let target = switch.context("草稿缺少文本开关")?;
    ensure!(sources.len() == 2, "需要两个文本框");
    let y = |i: usize| pair(&nodes[i]["pos"])[1];
    if y(sources[0]) > y(sources[1]) {
        sources.swap(0, 1);
    }
    ensure!(
        y(sources[0]) < y(sources[1]),
        "两个文本框高度相同，无法判断上下顺序"
    );
    // 只编辑已确认的单控件格式。若存在两份不同的草稿，不代替用户决定哪份有效。
    let sources = [sources[0], sources[1]];
    for (idx, field) in [
        (sources[0], "value"),
        (sources[1], "value"),
        (target, "Input"),
    ] {
        let node = &nodes[idx];
        ensure!(
            list(&node["widgets_values"]).len() == 1
                && (node["widgets_values_named"].is_null()
                    || node["widgets_values_named"].get(field) == Some(&node["widgets_values"][0])),
            "文本草稿的控件值不一致，请先核对原图"
        );
    }
    let selected = nodes[target]["widgets_values"][0]
        .as_u64()
        .filter(|&i| matches!(i, 1 | 2))
        .context("文本开关需要选择 1 或 2")?;
    ensure!(
        sources
            .iter()
            .all(|&idx| nodes[idx]["widgets_values"][0].is_string()),
        "文本草稿内容格式不匹配"
    );
    let native = catalog.get(SWITCH).is_none();
    let ids = sources.map(|idx| key(&nodes[idx]["id"]));
    let draft = if let Some(choice) = requested {
        ensure!(
            choice.original.as_ref() == original
                && choice.native == native
                && choice.ids == ids
                && matches!(choice.selected, 1 | 2),
            "草稿节点已变化，请重新选择"
        );
        choice.clone()
    } else {
        Draft {
            original: std::sync::Arc::new(original.clone()),
            ids,
            body: sources.map(|idx| text(&nodes[idx]["widgets_values"][0]).to_owned()),
            selected: selected as usize,
            native,
            reverse: false,
        }
    };
    let inputs = list(&nodes[target]["inputs"]);
    let mut links = vec![];
    for (i, name) in ["text1", "text2"].iter().enumerate() {
        let slot = inputs
            .iter()
            .position(|p| p["name"] == *name && p["type"] == "STRING" && p["link"].is_null())
            .context("开关缺少空闲的文本输入")?;
        links.push(((sources[draft.source(i)], 0), (target, slot)));
    }
    let mut note = format!(
        "原图未记录连线和输出。副本连接开关 #{}，新增 PreviewAny。初始顺序按画布从上到下建议。",
        key(&nodes[target]["id"])
    );
    if requested.is_some() {
        for (i, idx) in sources.into_iter().enumerate() {
            let node = &mut doc["nodes"][idx];
            node["widgets_values"][0] = json!(draft.body[i]);
            prompt::sync_fields(node, &["value".to_owned()]);
        }
    }
    if native {
        replace_switch(doc, catalog, target, &draft, sources)?;
        note.push_str(" 目录缺少 CR Text Input Switch，副本改用内置 BranchNode。text1 对应 branch0，text2 对应 branch1。");
    } else {
        if requested.is_some() {
            let node = &mut doc["nodes"][target];
            node["widgets_values"][0] = json!(draft.selected);
            prompt::sync_fields(node, &["Input".to_owned()]);
        }
        for (source, dest) in links {
            connect(doc, source, dest)?;
        }
    }
    partial::append_preview(doc, catalog, target, 0)?;
    Ok((note, draft))
}

/// 只在无连线的副本中替换已识别的两路文本开关。沿用编号和画布位置，
/// 不将原插件的端口、来源或帮助输出照搬到原版节点。两路原文都保留。
fn replace_switch(
    doc: &mut V,
    catalog: &V,
    target: usize,
    draft: &Draft,
    sources: [usize; 2],
) -> Result<()> {
    let meta = &catalog[branch::CLASS];
    ensure!(
        meta["python_module"] == "comfy_extras.nodes_logic"
            && branch::schema(meta)
            && meta["output_node"] != true,
        "后端缺少 {SWITCH}，也没有匹配的内置 BranchNode"
    );
    let old = &doc["nodes"][target];
    let inputs = list(&old["inputs"]);
    ensure!(
        inputs.len() == 3
            && inputs
                .iter()
                .any(|p| p["name"] == "Input" && p["type"] == "INT" && p["link"].is_null())
            && list(&old["outputs"]).len() == 2
            && old["outputs"][1]["name"] == "show_help"
            && old["outputs"][1]["type"] == "STRING"
            && old["widgets_values_named"]
                .as_object()
                .is_none_or(|fields| fields.len() == 1)
            && list(&doc["floatingLinks"]).is_empty(),
        "开关布局不匹配或含悬空线，无法安全替换为内置分支"
    );
    let mut node = prompt::create(branch::CLASS, meta, pair(&old["pos"]));
    ensure!(branch::active(&node), "内置分支端口布局不匹配");
    for field in ["id", "order", "pos", "flags", "title", "color", "bgcolor"] {
        if let Some(value) = old.get(field) {
            node[field] = value.clone();
        }
    }
    doc["nodes"][target] = node;
    // 新建节点有两个空槽。两路接完后按画布相同路径扩展第三个空槽，
    // 由真实连接派生隐藏的 branch_names，避免重开时选项或槽号改变。
    let before = doc.clone();
    for port in 0..2 {
        connect(doc, (sources[draft.source(port)], 0), (target, port))?;
    }
    crate::autogrow::after_links(doc, &before, catalog);
    let node = &mut doc["nodes"][target];
    ensure!(
        branch::choices(node) == ["branch0", "branch1"] && node["outputs"][0]["type"] == "STRING",
        "内置分支未生成预期的两个文本选项"
    );
    node["widgets_values"][0] = json!(format!("branch{}", draft.selected - 1));
    prompt::sync_named(node, meta);
    Ok(())
}
