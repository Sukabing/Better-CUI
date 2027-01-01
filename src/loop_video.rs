//! 循环视频节点的离线布局、时长提示和旧版音频时间线保护。
//! 只解释编辑状态，画布不读取模型、视频文件或运行采样器。
use crate::graph::*;
use serde_json::{Value as V, json};
use std::sync::LazyLock;

pub const PATCH: &str = "MiniMaxH3Loop";
pub const DECODE: &str = "MiniMaxH3LoopDecode";
pub const CONTROL: &str = "MiniMaxH3LoopControlVideo";
pub const INTERP: &str = "LoopInterpolate";
pub const REF: &str = "MiniMaxH3ReferenceToVideo";
pub const TIMELINE: &str = "MMAudioTimelineSampler";
pub const INVALID: &str = "时间线的帧率或生成策略与格式不符，请在属性中核对后修复。";
#[cfg(test)]
pub const CLASSES: [&str; 5] = [PATCH, DECODE, CONTROL, INTERP, REF];
static META: LazyLock<V> = LazyLock::new(|| {
    serde_json::from_str(include_str!("loop_video.json")).expect("已验证的循环视频声明")
});

const ORDER: [&str; 6] = [
    "fps",
    "timeline",
    "seed",
    "control_after_generate",
    "steps",
    "cfg",
];

/// 文件中的 11 个可选数据口没有 widget，不能把它们当成早于 fps 的控件。
/// 损坏的第四项也占一格，否则 steps/cfg 会前移，第一次编辑就损坏具名副本。
pub fn timeline(n: &V) -> bool {
    if n["type"] != TIMELINE {
        return false;
    }
    let values = list(&n["widgets_values"]);
    values.len() == 6
        && values[1].is_string()
        && values[2].is_u64()
        && values[4].is_u64()
        && values[5].is_number()
        && (n["widgets_values_named"]
            .as_object()
            .is_some_and(|o| ORDER.iter().all(|k| o.contains_key(*k)))
            || list(&n["inputs"])
                .iter()
                .filter_map(|p| p["widget"]["name"].as_str())
                .eq(["fps", "timeline", "seed", "steps", "cfg"]))
}

pub fn names(n: &V) -> Option<Vec<String>> {
    timeline(n).then(|| ORDER.map(String::from).into())
}

/// 画布统计、恢复和时段编辑共用同一条识别规则。返回原文切片，便于编辑器
/// 只替换左右两个数字，不必重新序列化整行提示词或改动 CRLF。
pub(crate) fn range_parts(line: &str) -> Option<(&str, &str, &str, [f64; 2])> {
    let (range, body) = line.split_once(':')?;
    let (start, end) = range.split_once('-')?;
    let (start, end) = (start.trim(), end.trim());
    let a = start.parse::<f64>().ok()?;
    let b = end.parse::<f64>().ok()?;
    (b.is_finite() && a >= 0. && b > a).then_some((start, end, body, [a, b]))
}

pub fn spans(body: &str) -> impl Iterator<Item = (f64, f64)> + '_ {
    let bounded = if body.len() <= 256 * 1024 { body } else { "" };
    bounded
        .lines()
        .filter_map(|line| range_parts(line).map(|(_, _, _, [a, b])| (a, b)))
}

fn invalid_rate(v: &V) -> bool {
    v[0].as_f64().is_none_or(|f| f <= 0.)
}
fn invalid_mode(v: &V) -> bool {
    !matches!(
        text(&v[3]),
        "fixed" | "randomize" | "increment" | "decrement"
    )
}

pub fn invalid(n: &V) -> bool {
    let v = &n["widgets_values"];
    timeline(n) && (invalid_rate(v) || invalid_mode(v))
}

/// 旧时间线会把另一份文稿和 CFG 数字留在备用帧率、种子策略两格。
/// 原版加载兼容节点后仍按控件名读取现稿，数字策略不推进种子。编辑 CFG 时
/// 不会同步改写该数字。只识别双表完全一致的布局，帧率接线还须另行查验。
pub(crate) fn wired_draft(n: &V, meta: &V) -> bool {
    let v = &n["widgets_values"];
    let named = &n["widgets_values_named"];
    meta["category"] == "Better-CUI/compat"
        && timeline(n)
        && v[0].is_string()
        && (v[3].is_number() || !invalid_mode(v))
        && named.as_object().is_some_and(|m| m.len() == ORDER.len())
        && ORDER.iter().enumerate().all(|(i, k)| named[*k] == v[i])
        && list(&n["inputs"])
            .iter()
            .filter(|p| !p["widget"].is_null() || ORDER.contains(&text(&p["name"])))
            .map(|p| (text(&p["name"]), text(&p["widget"]["name"])))
            .eq(["fps", "timeline", "seed", "steps", "cfg"].map(|k| (k, k)))
        && list(&n["inputs"])
            .iter()
            .any(|p| p["name"] == "fps" && !p["link"].is_null())
}

/// 只接受能从边表、目标输入、源端口和后端声明交叉验证的直接 FLOAT 连线。
/// 原版加载来自目标输入的连线时不会依赖旧 outputs.links 缓存。这里返回应当
/// 出现在 API 中的引用，编译器解析动态开关和旁路后还要再核对一次。
pub(crate) fn draft_fps(g: &V, n: &V, catalog: &V) -> Option<V> {
    if !wired_draft(n, &catalog[TIMELINE]) {
        return None;
    }
    let mut ports = list(&n["inputs"])
        .iter()
        .enumerate()
        .filter(|(_, p)| p["name"] == "fps");
    let (index, fps) = ports.next()?;
    if ports.next().is_some() || fps["type"] != "FLOAT" || !fps["link"].is_u64() {
        return None;
    }
    let target = |e: &V| *slot(e, 3) == n["id"] && *slot(e, 4) == index;
    let mut matches = list(&g["links"])
        .iter()
        .filter(|e| *slot(e, 0) == fps["link"] || target(e));
    let edge = matches.next()?;
    if matches.next().is_some()
        || *slot(edge, 0) != fps["link"]
        || !target(edge)
        || slot(edge, 5) != "FLOAT"
    {
        return None;
    }
    let from = slot(edge, 1);
    let port = port(edge, 2).ok()?;
    let mut sources = list(&g["nodes"]).iter().filter(|s| s["id"] == *from);
    let src = sources.next()?;
    if sources.next().is_some()
        || *from == n["id"]
        || matches!(src["mode"].as_u64(), Some(2 | 4))
        || src["outputs"][port]["type"] != "FLOAT"
        || catalog[text(&src["type"])]["output"][port] != "FLOAT"
    {
        return None;
    }
    Some(json!([key(from), port]))
}

/// 帧率插槽里偶尔存有另一份完整时间线。按原始字节比较，保留首尾空格、
/// CRLF 以及看似内容相同但换行不同的旧稿。只有完全重复或空串无需额外备份。
pub fn old_draft(n: &V) -> Option<&str> {
    let values = &n["widgets_values"];
    let old = values[0].as_str()?;
    (timeline(n) && !old.is_empty() && values[1] != old).then_some(old)
}

/// 只在明确点击时改两处无效值。不用正文猜测帧率，不更换实际的上游线。
/// 调用者决定保留哪份稿件，统一同步具名字段并保存一次撤销快照。
pub fn repair(n: &V) -> Option<V> {
    if !invalid(n) {
        return None;
    }
    let mut next = n.clone();
    let v = &mut next["widgets_values"];
    if invalid_rate(v) {
        v[0] = json!(24.0);
    }
    if invalid_mode(v) {
        v[3] = json!("fixed");
    }
    // 单独修复后也能立即导出。若用户随后改用旧稿，恢复窗口会再次同步正文。
    crate::prompt::sync_named(&mut next, &V::Null);
    Some(next)
}

pub fn offline(n: &V) -> Option<&'static V> {
    let class = text(&n["type"]);
    let v = list(&n["widgets_values"]);
    let ok = match (class, v.len()) {
        (PATCH, 1..=3) => {
            v[0].is_u64() && v.get(1).is_none_or(V::is_u64) && v.get(2).is_none_or(V::is_boolean)
        }
        (DECODE, 1) => v[0].is_u64(),
        (CONTROL, 4) => v[0].is_number() && v[1..].iter().all(V::is_u64),
        (INTERP, 3) => v[0].is_string() && v[1].is_u64() && v[2].is_number(),
        (REF, 5) => v[0].is_string() && v[1..4].iter().all(V::is_u64) && v[4].is_string(),
        (TIMELINE, 6) => timeline(n),
        _ => false,
    };
    ok.then(|| &META[class])
}

use crate::controls::local;

pub fn footer(class: &str) -> bool {
    matches!(class, PATCH | DECODE | CONTROL | INTERP)
}

pub fn hint(n: &V, keys: &[String], values: &V) -> Option<(&'static str, bool)> {
    let get = |name| local(n, keys, values, name);
    Some(match text(&n["type"]) {
        PATCH if get("views").is_some_and(|v| v == 2) => ("双视角不支持 Fun ControlNet", true),
        PATCH => ("环绕采样 · 使用循环解码", false),
        DECODE => ("去除两端填充，保留一个周期", false),
        INTERP => ("含尾帧到首帧 · 总帧数 × 倍率", false),
        CONTROL if get("length").and_then(V::as_u64).is_some_and(|v| v < 22) => {
            ("至少需要 22 帧", true)
        }
        CONTROL if get("cycles").is_some_and(|v| v == 0) => ("按源帧率自动选择循环次数", false),
        CONTROL => ("控制帧包含两端填充和尾段", false),
        _ => return None,
    })
}

/// 与上游 build 一样将长度向上对齐到 17k+5。输入接线后实际值尚不可知。
/// 编辑中的数值可能超出目录上限，运算前按节点有效范围筛选。
pub fn summary(n: &V, keys: &[String], values: &V) -> Option<String> {
    let get = |name| local(n, keys, values, name);
    match text(&n["type"]) {
        CONTROL => {
            let length = get("length")?.as_u64()?;
            let pad = get("pad_clips")?.as_u64()?;
            if !(22..=3600).contains(&length) || !(1..=8).contains(&pad) {
                return None;
            }
            let period = (length - 5).div_ceil(17) * 17;
            let total = period + 34 * pad + 5;
            Some(format!(
                "单周期 {period} 帧 · {:.2} 秒\n控制序列 {total} 帧 · 首帧索引 {}",
                period as f64 / 24.,
                17 * pad
            ))
        }
        INTERP => {
            let fps = get("fps")?.as_f64()?;
            let factor = get("multiplier")?.as_u64()?;
            ((1.0..=240.0).contains(&fps) && (2..=8).contains(&factor))
                .then(|| format!("输出 {:.2} fps · 保持循环时长", fps * factor as f64))
        }
        TIMELINE if timeline(n) => {
            let body = get("timeline")?.as_str()?;
            let (ranges, end) =
                spans(body).fold((0, 0.0f64), |(count, end), (_, b)| (count + 1, end.max(b)));
            (ranges > 0).then(|| format!("识别到 {ranges} 个时段 · 最晚结束 {end:.2} 秒"))
        }
        _ => None,
    }
}

/// 仅在隔离服务运行内置闭环插帧。避免误触其他版本自动下载权重。
pub fn fixture(m: &V) -> anyhow::Result<()> {
    crate::video_sr::fixture(m)?;
    for name in [
        PATCH,
        DECODE,
        CONTROL,
        INTERP,
        "BCUI_LoopProbe",
        "BCUI_LoopRefs",
        "BCUI_LoopTrace",
    ] {
        anyhow::ensure!(
            m[name]["python_module"] == "custom_nodes.better_loop_fixture",
            "需要已安装 Loop 的隔离服务"
        );
    }
    Ok(())
}

/// H3 视频和伴音按端口尾号配对，图片、独立音频与其它可增长组没有这个约束。
pub const VIDEO: &str = "ref_videos.ref_video_";
pub const TRACK: &str = "ref_video_audios.ref_video_audio_";

/// 按核心节点交给编码器的顺序生成引用。伴音先于对应视频，独立音频排在最后；
/// 有连线但缺少配对视频的伴音不会分配编号，也不会删除这条线。
pub fn references(n: &V) -> (Vec<String>, usize) {
    let mut names = Vec::new();
    let slots = |prefix: &str| {
        list(&n["inputs"])
            .iter()
            .filter(|p| !p["link"].is_null())
            .filter_map(move |p| text(&p["name"]).strip_prefix(prefix)?.parse::<usize>().ok())
            .collect::<Vec<_>>()
    };
    for (i, _) in slots("ref_images.ref_image_").iter().enumerate() {
        names.push(format!("<Picture {}>", i + 1));
    }
    let mut tracks = slots(TRACK);
    let mut audio = 0;
    for (i, j) in slots(VIDEO).iter().enumerate() {
        if let Some(pos) = tracks.iter().position(|k| k == j) {
            tracks.remove(pos);
            audio += 1;
            names.push(format!("<Audio {audio}>"));
        }
        names.push(format!("<Video {}>", i + 1));
    }
    for _ in slots("ref_audios.ref_audio_") {
        audio += 1;
        names.push(format!("<Audio {audio}>"));
    }
    (names, tracks.len())
}
