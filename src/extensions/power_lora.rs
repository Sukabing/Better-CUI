//! rgthree 的 Power Lora Loader 把 LoRA 存在自绘控件中。后端只声明 model 和 clip，
//! 其余参数由前端按控件顺序传入。不能按静态目录推导，也不能套用 LoraManager 的标签。
use crate::{
    graph::{key, list, port, slot, text},
    prompt,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value as V, json};

mod editor;
pub(crate) use editor::editor;

pub const CLASS: &str = "Power Lora Loader (rgthree)";
const HEADER: &str = "PowerLoraLoaderHeaderWidget";
const BUTTON: &str = "➕ Add Lora";
const MODE: &str = "Show Strengths";
const SINGLE: &str = "Single Strength";
const DUAL: &str = "Separate Model & Clip";

fn schema(meta: &V) -> bool {
    prompt::fields(meta).count() == 2
        && prompt::spec(meta, "model")[0] == "MODEL"
        && prompt::spec(meta, "clip")[0] == "CLIP"
        && matches!(list(&meta["output"]), [a, b] if a == "MODEL" && b == "CLIP")
}

pub fn initialize(n: &mut V, meta: &V) {
    if n["type"] == CLASS && schema(meta) {
        n["widgets_values"] = json!([{}, {"type":HEADER}, {}, ""]);
        n["properties"][MODE] = json!(SINGLE);
        n["properties"]["Match"] = json!("");
        n["size"] = json!([355, 160]);
    }
}

fn row_key(name: &str) -> bool {
    name.strip_prefix("lora_").is_some_and(|s| {
        s == "0" || !s.is_empty() && !s.starts_with('0') && s.bytes().all(|c| c.is_ascii_digit())
    })
}

fn check_row(row: &V) -> Result<()> {
    ensure!(
        row["on"].is_boolean()
            && row
                .get("lora")
                .is_some_and(|v| v.is_string() || v.is_null())
            && row["strength"].is_number()
            && (row["strengthTwo"].is_number() || row["strengthTwo"].is_null()),
        "LoRA 条目的开关、名称或权重格式不兼容"
    );
    Ok(())
}

/// 只保留真实行的原数组下标。旧版文件可能省略头部、分隔符或添加按钮。
/// 即使禁用，条目也必须保留位置，防止后续权重错配。
pub struct Layout {
    pub rows: Vec<usize>,
    pub dual: bool,
    header: Option<usize>,
    button: bool,
    // 含 lora_0 的手写 API 可能使用稀疏编号。只有这类节点保留显式键名。
    keys: Vec<String>,
}

impl Layout {
    pub fn read(n: &V, meta: &V) -> Result<Self> {
        ensure!(
            n["type"] == CLASS
                && (meta.is_null() || schema(meta))
                && n["properties"]["better_cui_api_placeholder"] != true
                && (n["properties"].is_object() || n["properties"].is_null()),
            "请核对 rgthree 的节点目录或重新导入 API"
        );
        let mut model = false;
        let mut clip = false;
        for p in list(&n["inputs"]) {
            match text(&p["name"]) {
                "model" if !model && p["type"] == "MODEL" => model = true,
                "clip" if !clip && p["type"] == "CLIP" => clip = true,
                _ => anyhow::bail!("Power Lora Loader 输入端口不兼容"),
            }
        }
        let outputs = list(&n["outputs"]);
        ensure!(
            outputs.is_empty()
                || matches!(outputs, [a,b] if a["type"]=="MODEL" && b["type"]=="CLIP"),
            "Power Lora Loader 输出端口不兼容"
        );
        let dual = match n["properties"].get(MODE) {
            None => false,
            Some(mode) if mode == SINGLE => false,
            Some(mode) if mode == DUAL => true,
            _ => anyhow::bail!("无法识别 LoRA 权重模式"),
        };
        let values = n["widgets_values"]
            .as_array()
            .context("缺少 LoRA 控件数组")?;
        let mut rows = vec![];
        let mut header = None;
        let mut button = false;
        for (i, v) in values.iter().enumerate() {
            if v.get("lora").is_some() {
                check_row(v).with_context(|| format!("第 {} 个控件无效", i + 1))?;
                rows.push(i);
            } else if v["type"] == HEADER && header.is_none() && rows.is_empty() {
                header = Some(i);
            } else if v == "" && i + 1 == values.len() {
                button = true;
            } else {
                ensure!(
                    v.is_null() || v.as_object().is_some_and(|o| o.is_empty()),
                    "无法识别第 {} 个 LoRA 控件，请核对插件版本",
                    i + 1
                );
            }
        }
        // 具名副本可有插件自带的其他信息，不允许丢掉只存在于具名表中的 LoRA。
        let mut keys = vec![];
        if !n["widgets_values_named"].is_null() {
            let named = n["widgets_values_named"]
                .as_object()
                .context("具名控件表格式不兼容")?;
            let mut names = std::collections::HashMap::new();
            for (name, item) in named.iter().filter(|(k, _)| k.starts_with("lora_")) {
                ensure!(row_key(name), "无法识别具名 LoRA 条目");
                names
                    .entry(item)
                    .or_insert_with(std::collections::VecDeque::new)
                    .push_back(name);
            }
            if !names.is_empty() {
                // 两次保存可能按不同键序写入对象。比较条目及其重复次数，避免覆盖具名表中的扩展字段。
                for &i in &rows {
                    let name = names
                        .get_mut(&values[i])
                        .and_then(|group| group.pop_front())
                        .context("LoRA 数组与具名条目不一致")?;
                    if named.contains_key("lora_0") {
                        keys.push(name.clone());
                    }
                }
                ensure!(
                    names.values().all(|group| group.is_empty()),
                    "具名表中存在额外 LoRA 条目"
                );
            }
        }
        Ok(Self {
            rows,
            dual,
            header,
            button,
            keys,
        })
    }
}

/// model 和 clip 都是可选输入。节点漏存端口时，通用必填项检查无法区分
/// 用户主动断开和画布仍有入边。只核对当前实例所在图里指向本节点的边。
fn check_links(n: &V, links: &V) -> Result<()> {
    const ERROR: &str = "Power Lora Loader 的 model/clip 输入与画布连线不一致，请检查接线";
    let mut incoming = [None, None];
    let id = &n["id"];
    for edge in list(links) {
        let dest = slot(edge, 3);
        // 同类型 ID 直接比较。仅在混用数字和字符串的旧图里转换编号。
        if dest != id && (dest.is_string() == id.is_string() || key(dest) != key(id)) {
            continue;
        }
        let target = incoming.get_mut(port(edge, 4)?).context(ERROR)?;
        ensure!(target.replace(slot(edge, 0)).is_none(), ERROR);
    }
    ensure!(incoming[0].is_none() || incoming[0] != incoming[1], ERROR);
    for (i, edge) in incoming.into_iter().enumerate() {
        let link = n["inputs"][i].get("link").filter(|v| !v.is_null());
        ensure!(edge == link, ERROR);
    }
    Ok(())
}

/// 在提交副本中调整第二权重。文件可能保留单权重模式之前的旧值，不能把它送给 CLIP。
pub fn serialize(n: &V, meta: &V, links: &V) -> Result<V> {
    let layout = Layout::read(n, meta)?;
    check_links(n, links)?;
    let values = &n["widgets_values"];
    let mut input = json!({});
    if let Some(i) = layout.header {
        input[HEADER] = values[i].clone();
    }
    for (pos, i) in layout.rows.into_iter().enumerate() {
        let mut row = values[i].clone();
        ensure!(
            row["on"] != true || !text(&row["lora"]).trim().is_empty(),
            "第 {} 个启用的 LoRA 没有文件名",
            pos + 1
        );
        if layout.dual {
            if row["strengthTwo"].is_null() {
                row["strengthTwo"] = json!(1);
            }
        } else {
            row.as_object_mut().unwrap().remove("strengthTwo");
        }
        let name = layout
            .keys
            .get(pos)
            .cloned()
            .unwrap_or_else(|| format!("lora_{}", pos + 1));
        input[name] = row;
    }
    if layout.button {
        input[BUTTON] = json!("");
    }
    Ok(input)
}

/// API 没有 Show Strengths 属性。Python 按字典顺序加载，不能按编号或文件名排序。
/// 混合单、双权重时，缺省的 CLIP 值沿用模型权重，与后端收到原 API 时一致。
pub fn restore(n: &mut V, meta: &V, input: &V) -> Result<()> {
    ensure!(schema(meta), "请核对 Power Lora Loader 的后端目录");
    let mut rows = vec![];
    let mut dual = false;
    let inputs = input.as_object().context("LoRA 输入不是对象")?;
    for (k, v) in inputs {
        match k.as_str() {
            "model" | "clip" if v.is_array() => (),
            HEADER if v["type"] == HEADER => (),
            BUTTON if v == "" => (),
            name if row_key(name) => {
                check_row(v).with_context(|| format!("无效的 {name}"))?;
                dual |= v["strengthTwo"].is_number();
                rows.push(v.clone());
            }
            _ => anyhow::bail!("无法识别 LoRA 输入 {k}，请核对插件版本"),
        }
    }
    let mut values = vec![];
    if let Some(header) = input.get(HEADER) {
        values.extend([json!({}), header.clone()]);
    }
    if dual {
        for row in &mut rows {
            if row["strengthTwo"].is_null() {
                row["strengthTwo"] = row["strength"].clone();
            }
        }
        n["properties"][MODE] = json!(DUAL);
    }
    if inputs.contains_key("lora_0") {
        let names = inputs.keys().filter(|k| row_key(k));
        n["widgets_values_named"] = V::Object(names.cloned().zip(rows.iter().cloned()).collect());
    }
    values.extend(rows);
    if let Some(button) = input.get(BUTTON) {
        values.extend([json!({}), button.clone()]);
    }
    n["widgets_values"] = V::Array(values);
    Ok(())
}

/// 只有实际修改列表才同步具名副本。切换节点模式或仅查看面板都保留原始文件。
pub fn changed(before: &V, n: &mut V, meta: &V) -> Result<()> {
    if n["type"] != CLASS
        || (before["widgets_values"] == n["widgets_values"]
            && before["properties"][MODE] == n["properties"][MODE])
    {
        return Ok(());
    }
    let old = Layout::read(before, meta)?;
    if let Some(named) = n.get_mut("widgets_values_named").and_then(V::as_object_mut) {
        named.retain(|k, _| !row_key(k));
    }
    let layout = Layout::read(n, meta)?;
    if n["widgets_values_named"].is_object() {
        // 调序只改对应位置的条目。增删后重新编号，防止新行覆盖旧稀疏键。
        let base = usize::from(old.keys.is_empty());
        let keep = old.keys.len() == layout.rows.len();
        for (pos, i) in layout.rows.into_iter().enumerate() {
            let name = if keep {
                old.keys[pos].clone()
            } else {
                format!("lora_{}", pos + base)
            };
            n["widgets_values_named"][name] = n["widgets_values"][i].clone();
        }
    }
    Ok(())
}
