//! 插件的离线控件和手动种子操作。这里的声明只供编辑器使用，绝不注入
//! 后端节点目录。提交和缺失节点检查仍以真实 /object_info 为准。
use crate::graph::{list, text};
use anyhow::{Result, ensure};
use serde_json::{Value as V, json};
use std::sync::LazyLock;

/// 枚举中的布尔选项不能当开关。动态节点按当前分支解析点分名称，
/// 缺少匹配声明时不冒险改值。已接线端口的本地备用值始终保留。
pub fn toggleable(n: &V, meta: &V, k: &str, value: &V) -> bool {
    if !value.is_boolean() {
        return false;
    }
    let root = crate::prompt::spec(meta, k);
    let valid = if !root.is_null() {
        root[0] == "BOOLEAN" && root[1]["forceInput"] != true
    } else if crate::dynamic::enabled(meta) {
        crate::dynamic::layout(n, meta)
            .iter()
            .any(|(name, s)| name == k && s[0] == "BOOLEAN")
    } else {
        true
    };
    valid
        && !list(&n["inputs"])
            .iter()
            .any(|p| !p["link"].is_null() && (p["name"] == k || p["widget"]["name"] == k))
}

/// 接线优先于本地备用值。属性摘要和画布提示要共享同一判定，避免
/// 让用户误以为覆盖参数已生效。兼容对象与位置数组两种序列化布局。
pub(crate) fn local<'a>(n: &V, keys: &[String], values: &'a V, name: &str) -> Option<&'a V> {
    if list(&n["inputs"])
        .iter()
        .any(|p| !p["link"].is_null() && (p["name"] == name || p["widget"]["name"] == name))
    {
        return None;
    }
    if values.is_object() {
        values.get(name)
    } else {
        values.get(keys.iter().position(|k| k == name)?)
    }
}

/// 动态选项按实际展开顺序寻址。VHS 的格式专属字段不在普通声明中。
/// 属性、画布弹窗和拖动必须使用同一顺序，否则可能把步长用到相邻控件。
pub(crate) struct Specs<'a> {
    meta: &'a V,
    offline_numbers: Option<&'static V>,
    extra: Vec<(String, V)>,
    layout: Vec<(String, &'a V)>,
}

impl<'a> Specs<'a> {
    pub fn read(node: &V, meta: &'a V) -> Self {
        let mut extra = crate::vhs::extra_specs(node, meta);
        // BranchNode 的下拉项取自本实例已接线的端口。后端声明仍为 STRING，
        // 所以只给编辑器提供候选，避免改变 API 导出、输入类型或其他同名字段。
        let selector = crate::graph::branch::active(node);
        if selector {
            let choices = crate::graph::branch::choices(node);
            extra.push((
                "branch".into(),
                json!([choices,{"widgetType":"COMFY_BRANCH_SELECTOR"}]),
            ));
            extra.push(("branch_names".into(), json!(["ARRAY",{"hidden":true}])));
        }
        Self {
            meta,
            // 没有目录时，弹窗、属性面板和拖动必须沿用相同的内置数值范围。
            // 已安装插件即便缺少某个字段，也不能从其他版本补造声明。
            offline_numbers: (meta.is_null() && !selector)
                .then(|| &crate::canvas::numbers::OFFLINE[text(&node["type"])]),
            extra,
            layout: if crate::dynamic::enabled(meta) {
                crate::dynamic::layout(node, meta)
            } else {
                vec![]
            },
        }
    }

    pub fn get(&self, index: usize, name: &str) -> &V {
        if let Some((_, s)) = self.layout.get(index) {
            return s;
        }
        if let Some(numbers) = self.offline_numbers {
            return &numbers[name];
        }
        self.extra
            .iter()
            .find(|(k, _)| k == name)
            .map_or_else(|| crate::prompt::spec(self.meta, name), |(_, s)| s)
    }
}

/// 种子策略是前端附加项，后端的输入目录中通常没有同名字段。
pub(crate) fn options<'a>(field: &str, spec: &'a V) -> &'a [V] {
    static MODES: LazyLock<V> =
        LazyLock::new(|| json!(["fixed", "increment", "decrement", "randomize"]));
    if field == "control_after_generate" && crate::prompt::options(spec).is_empty() {
        list(&MODES)
    } else {
        crate::prompt::options(spec)
    }
}

/// 只把单选标量交给普通列表。插件的结构化数据、复选框和只读字段不能
/// 被箭头或键盘改写。动态选项的 key 才是工作流中需要保存的值。
pub(crate) fn single(field: &str, spec: &V, value: &V) -> bool {
    let opts = options(field, spec);
    !opts.is_empty()
        && !value.is_array()
        && !value.is_object()
        && (field == "control_after_generate" || crate::prompt::widget(spec))
        && ![
            "read_only",
            "disabled",
            "hidden",
            "multi_select",
            "multiselect",
            "multiple",
        ]
        .iter()
        .any(|k| spec[1][*k] == true)
        && opts.iter().all(|entry| {
            matches!(
                crate::dynamic::choice(spec, entry),
                V::String(_) | V::Number(_) | V::Bool(_)
            )
        })
}

/// 先按 JSON 原类型查找。兼容历史文件中的字符串数字时，只有唯一的
/// 同名候选才允许步进，不能把两个不同类型的选项静默合并。
pub(crate) fn position(opts: &[V], spec: &V, value: &V) -> Option<usize> {
    let get = |entry| crate::dynamic::choice(spec, entry);
    if let Some(i) = opts.iter().position(|entry| get(entry) == value) {
        return Some(i);
    }
    let label = |v: &V| {
        if v.is_f64() {
            v.as_f64().unwrap().to_string()
        } else {
            crate::graph::key(v)
        }
    };
    let old = label(value);
    let mut matches = opts.iter().enumerate().filter(|(_, entry)| {
        get(entry)
            .as_str()
            .map_or_else(|| label(get(entry)) == old, |s| s == old)
    });
    let i = matches.next()?.0;
    matches.next().is_none().then_some(i)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Choice {
    pub index: Option<usize>,
    pub len: usize,
}

impl Choice {
    /// 缺失的模型没有相邻项，必须从列表明确选择。首尾不循环。
    pub fn neighbor(self, side: i32) -> Option<usize> {
        let i = self.index?;
        match side {
            -1 => i.checked_sub(1),
            1 if i + 1 < self.len => Some(i + 1),
            _ => None,
        }
    }
}

/// 布局阶段只保存下标和长度。提交时在最新声明上重新解析并复制单个
/// 目标值，避免每个节点长驻一份模型目录或沿用已失效的动态端口。
pub(crate) fn choices(
    n: &V,
    meta: &V,
    defs: &[V],
    catalog: &V,
    fields: &[String],
    step: Option<(usize, i32)>,
) -> Vec<(usize, Choice, Option<V>)> {
    let values = crate::prompt::effective_values(n, meta, fields);
    let specs = Specs::read(n, meta);
    let moss = crate::moss::View::read(n, meta);
    fields
        .iter()
        .enumerate()
        .filter_map(|(j, k)| {
            if step.is_some_and(|(slot, _)| slot != j)
                || crate::extensions::lora_list(text(&n["type"]))
                || n["type"] == crate::extensions::TRIGGER && k == "toggle_trigger_words"
                || crate::director::known(n) && crate::director::internal(k)
                || crate::extensions::hidden(k)
                || crate::impact::hidden(n, k)
                || crate::filename::hidden(n, fields, k)
                || moss.as_ref().is_some_and(|v| j != 0 || v.hidden(n, k))
            {
                return None;
            }
            // 同名控件可能在多个动态分支中出现，位置数组按真实下标读取。
            if list(&n["inputs"])
                .iter()
                .any(|p| !p["link"].is_null() && (p["name"] == *k || p["widget"]["name"] == *k))
            {
                return None;
            }
            let value = if values.is_object() {
                values.get(k)?
            } else {
                values.get(j)?
            };
            let binding = crate::subgraph::bindings::resolve(defs, n, k, catalog);
            let (field, spec) = binding
                .as_ref()
                .map_or((k.as_str(), specs.get(j, k)), |b| (b.field, b.spec));
            if !single(field, spec, value) {
                return None;
            }
            let opts = options(field, spec);
            let choice = Choice {
                index: position(opts, spec, value),
                len: opts.len(),
            };
            let next = step
                .and_then(|(_, side)| choice.neighbor(side))
                .map(|i| crate::dynamic::choice(spec, &opts[i]).clone());
            Some((j, choice, next))
        })
        .collect()
}

pub const EASY: &str = "easy seed";
pub const RTX: &str = "RTXVideoSuperResolution";

// 从隔离服务的 0.1.3 声明保留控件类型、选项和数值边界。没有 SDK 时不猜测
// 新版质量枚举。无法识别的分支、额外尾部字段交给原来的通用 JSON 编辑器。
static OFFLINE: LazyLock<V> = LazyLock::new(|| {
    serde_json::from_str(include_str!("controls.json")).expect("已校验的离线控件定义")
});

pub fn editor_meta<'a>(node: &V, catalog: &'a V) -> &'a V {
    let class = text(&node["type"]);
    let live = &catalog[class];
    if !live.is_null() {
        return live;
    }
    if crate::graph::branch::active(node) {
        return &crate::graph::branch::META;
    }
    if crate::director::known(node) {
        return &crate::director::META;
    }
    if crate::rgseed::known(node) {
        return &crate::rgseed::META;
    }
    if let Some(meta) = crate::video_sr::offline(node)
        .or_else(|| crate::impact::offline(node))
        .or_else(|| crate::loop_video::offline(node))
        .or_else(|| crate::h3::offline(node))
        .or_else(|| crate::mmaudio::offline(node))
        .or_else(|| crate::saved_widgets::offline(node))
    {
        return meta;
    }
    if crate::batch_io::known(node) {
        return &OFFLINE[class];
    }
    let v = &node["widgets_values"];
    match class {
        crate::multiline::EXPAND | crate::multiline::CAPTION if list(v).len() == 8 => {
            &OFFLINE[class]
        }
        crate::multiline::JSON_PAGE if crate::multiline::json_page(node) => &OFFLINE[class],
        crate::multiline::TAGGER if list(v).len() == 16 => &OFFLINE[class],
        "TagCombiner"
            if list(&node["inputs"])
                .iter()
                .any(|p| p["name"] == "texts.text_0") =>
        {
            &OFFLINE[class]
        }
        crate::filename::LM if list(v).len() == 11 => &OFFLINE[class],
        crate::filename::NOTIFY if list(v).len() == 2 => &OFFLINE[class],
        "String" | "Float" | "Int" if list(v).len() == 1 && v[0].is_string() => &OFFLINE[class],
        "BatchImagesNode" | "BatchMasksNode" | "BatchLatentsNode" => &OFFLINE[class],
        "TextEncodeMOSSImageEdit" if list(v).len() == 3 => &OFFLINE[class],
        crate::moss::CLASS if list(v).len() == 54 => &crate::moss::META,
        crate::switches::CLASS => &OFFLINE[crate::switches::CLASS],
        EASY if easy(node) => &OFFLINE[EASY],
        RTX => {
            let expected = match text(&v[0]) {
                "scale by multiplier" => 3,
                "target dimensions" => 4,
                _ => return live,
            };
            if list(v).len() == expected
                && matches!(text(&v[expected - 1]), "LOW" | "MEDIUM" | "HIGH" | "ULTRA")
            {
                &OFFLINE[RTX]
            } else {
                live
            }
        }
        _ => live,
    }
}

/// Easy Use 的最后一个 null 是按钮的序列化占位，不能拿它当参数编辑或提交。
pub fn easy(n: &V) -> bool {
    let v = &n["widgets_values"];
    n["type"] == EASY
        && v[0].is_u64()
        && matches!(
            text(&v[1]),
            "fixed" | "increment" | "decrement" | "randomize"
        )
        && (list(v).len() == 2 || (list(v).len() == 3 && v[2].is_null()))
}

pub fn linked(n: &V) -> bool {
    list(&n["inputs"])
        .iter()
        .any(|p| (p["name"] == "seed" || p["widget"]["name"] == "seed") && !p["link"].is_null())
}

pub fn button(online: bool) -> &'static str {
    if online {
        "随机种子并运行一次"
    } else {
        "随机固定种子"
    }
}

/// 对齐 Easy Use 的手动按钮，生成 [0, 2^50) 的精确整数并固定。
/// 返回副本让调用方能在创建撤销点前完成所有检查。此函数不触发网络。
pub fn randomize(n: &V) -> Result<V> {
    ensure!(
        easy(n) && !linked(n),
        "此种子由上游提供或当前控件格式不受支持"
    );
    let mut n = n.clone();
    let seed = rand::random_range(0u64..(1 << 50));
    n["widgets_values"][0] = json!(seed);
    n["widgets_values"][1] = json!("fixed");
    if n["widgets_values_named"].is_object() {
        n["widgets_values_named"]["seed"] = json!(seed);
        n["widgets_values_named"]["control_after_generate"] = json!("fixed");
    }
    Ok(n)
}

/// 动态分支可能比文件保存时多几行。扩大画布的绘制和命中区域即可，
/// 避免仅因打开旧工作流就在保存时改写所有节点尺寸。
pub fn min_height(n: &V, meta: &V) -> f32 {
    if crate::director::known(n) {
        return 820.;
    }
    if crate::video_edit::field(n).is_some() {
        return 316.;
    }
    let batch = crate::batch_io::height(n, meta);
    if batch > 0. {
        return batch;
    }
    let video = crate::video_sr::supported(text(&n["type"]))
        || crate::loop_video::footer(text(&n["type"]))
        || crate::h3::footer(text(&n["type"]));
    let switch = n["type"] == crate::impact::SWITCH;
    let rows = if video || crate::impact::supported(text(&n["type"])) {
        crate::prompt::names(n, meta)
            .len()
            .max(list(&n["widgets_values"]).len())
    } else if crate::prompt::fields(meta).any(|(_, s)| s[0] == crate::autogrow::TYPE) {
        crate::prompt::names(n, meta).len()
    } else if n["type"] == crate::switches::CLASS {
        3
    } else if n["type"] == crate::primitive::CLASS {
        list(&n["widgets_values"]).len()
    } else if crate::rgseed::known(n) {
        4
    } else if easy(n) {
        2 + usize::from(!linked(n))
    } else if crate::dynamic::enabled(meta) {
        crate::dynamic::layout(n, meta).len()
    } else {
        return 0.;
    };
    let data = list(&n["inputs"])
        .iter()
        .filter(|p| !p["widget"].is_object())
        .count();
    14. + 22. * (data.max(list(&n["outputs"]).len()) + rows) as f32
        + if video || switch { 28. } else { 0. }
}
