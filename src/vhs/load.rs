//! VHS.core.js 的 useKVState 把旧尺寸拆成两个控件。这里仅迁移临时值，
//! 用户实际编辑后才把工作流的旧数组或旧对象替换为新版对象。
use super::{FFMPEG, LOAD, prompt, reset_preview};
use crate::graph::{list, text};
use serde_json::{Value as V, json};
use std::borrow::Cow;

const PATH: &str = "VHS_LoadVideoPath";
const FFMPEG_PATH: &str = "VHS_LoadVideoFFmpegPath";
const LAYOUT: &str = "VHS 视频控件与插件声明不匹配，请核对保存格式和插件版本";
const SIZE: &str = "无法还原 VHS force_size，请核对尺寸模式和自定义宽高";
const DIMENSIONS: [&str; 2] = ["custom_width", "custom_height"];

pub(crate) fn is_loader(class: &str) -> bool {
    matches!(class, LOAD | PATH | FFMPEG | FFMPEG_PATH)
}

fn valid(k: &str, v: &V) -> bool {
    match k {
        "video" | "format" | "force_size" => v.is_string(),
        "force_rate" | "start_time" => v.as_f64().is_some_and(|x| x >= 0.),
        "select_every_nth" => v.as_u64().is_some_and(|x| x > 0),
        "frame_load_cap" | "skip_first_frames" | "custom_width" | "custom_height" => v.is_u64(),
        _ => true,
    }
}

/// 原版 convDict 只对两种经典节点定义了六项数组。旧版 Better-CUI 还可能
/// 按现代后端顺序保存位置数组，其中 FFmpeg 最后一项为秒数，不能当成帧数。
fn positional(n: &V, m: &V) -> Result<V, &'static str> {
    let a = n["widgets_values"].as_array().ok_or(LAYOUT)?;
    let ffmpeg = matches!(text(&n["type"]), FFMPEG | FFMPEG_PATH);
    let legacy = !ffmpeg && a.len() == 6 && a[2].is_string();
    let mut keys = vec!["video", "force_rate"];
    if legacy {
        keys.push("force_size");
    } else {
        keys.extend(DIMENSIONS);
    }
    keys.push("frame_load_cap");
    if ffmpeg {
        keys.push("start_time");
    } else {
        keys.extend(["skip_first_frames", "select_every_nth"]);
    }
    if !legacy && a.len() == keys.len() + 1 {
        keys.push("format");
    }
    if a.len() != keys.len() {
        return Err(LAYOUT);
    }
    let mut out = json!({});
    for (k, v) in keys.into_iter().zip(a) {
        if !valid(k, v)
            || k != "force_size" && !prompt::widget(prompt::spec(m, k))
            || n["widgets_values_named"]
                .get(k)
                .is_some_and(|other| other != v)
        {
            return Err(LAYOUT);
        }
        out[k] = v.clone();
    }
    Ok(out)
}

fn edge(s: &str) -> Result<u64, &'static str> {
    if s == "?" {
        return Ok(0);
    }
    if !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(SIZE);
    }
    s.parse().map_err(|_| SIZE)
}

fn connected(n: &V, name: &str) -> bool {
    list(&n["inputs"])
        .iter()
        .any(|p| p["name"] == name && !p["link"].is_null())
}

/// None 表示保留用户指定的单边，0 表示由视频原始宽高比决定。
/// 画布的连线记录在 inputs，API 导入的连线则还在控件值中，始终以连线为准。
fn migrate(n: &V, m: &V, v: &mut Cow<'_, V>, api: bool) -> Result<(), &'static str> {
    if prompt::widget(prompt::spec(m, "force_size")) {
        return Ok(());
    }
    if connected(n, "force_size") {
        return Err("VHS force_size 已停用，请先断开旧尺寸连线并设置宽高");
    }
    let Some(mode) = v.get("force_size") else {
        return Ok(());
    };
    let size = match mode.as_str().ok_or(SIZE)? {
        "Disabled" => [Some(0), Some(0)],
        "Custom Width" => [None, Some(0)],
        "Custom Height" => [Some(0), None],
        "Custom" => [None, None],
        preset => {
            let (w, h) = preset.split_once('x').ok_or(SIZE)?;
            if w == "?" && h == "?" {
                return Err(SIZE);
            }
            [Some(edge(w)?), Some(edge(h)?)]
        }
    };
    for (k, replacement) in DIMENSIONS.into_iter().zip(size) {
        let spec = prompt::spec(m, k);
        if spec[0] != "INT" || !prompt::widget(spec) {
            return Err(LAYOUT);
        }
        if connected(n, k) || api && v[k].is_array() {
            continue;
        }
        let value = replacement.or_else(|| v[k].as_u64()).ok_or(SIZE)?;
        if spec[1]["max"].as_u64().is_some_and(|max| value > max) {
            return Err(SIZE);
        }
        v.to_mut()[k] = json!(value);
    }
    v.to_mut().as_object_mut().unwrap().remove("force_size");
    Ok(())
}

pub(crate) fn values<'a>(n: &'a V, m: &V) -> Result<Cow<'a, V>, &'static str> {
    if !prompt::widget(prompt::spec(m, "video")) {
        return Err(LAYOUT);
    }
    let mut v = if let Some(map) = n["widgets_values"].as_object() {
        if map.iter().any(|(key, value)| {
            !valid(key, value) && prompt::widget(prompt::spec(m, key)) && !connected(n, key)
        }) {
            return Err(LAYOUT);
        }
        Cow::Borrowed(&n["widgets_values"])
    } else {
        Cow::Owned(positional(n, m)?)
    };
    migrate(n, m, &mut v, false)?;
    Ok(v)
}

pub(crate) fn api_values<'a>(n: &V, m: &V, input: &'a V) -> anyhow::Result<Cow<'a, V>> {
    let mut v = Cow::Borrowed(input);
    if is_loader(text(&n["type"])) && input.get("force_size").is_some() {
        migrate(n, m, &mut v, true).map_err(anyhow::Error::msg)?;
    }
    Ok(v)
}

pub(super) fn changed(n: &mut V, m: &V, old: &V) -> anyhow::Result<()> {
    let before = values(old, m).map_err(anyhow::Error::msg)?;
    if let Cow::Owned(v) = values(n, m).map_err(anyhow::Error::msg)? {
        n["widgets_values"] = v;
    }
    if !prompt::widget(prompt::spec(m, "force_size")) {
        if let Some(named) = n.get_mut("widgets_values_named").and_then(V::as_object_mut) {
            named.remove("force_size");
        }
        for k in ["widgets_values", "widgets_values_named"] {
            if let Some(params) = n
                .get_mut(k)
                .and_then(|v| v.get_mut("videopreview"))
                .and_then(|p| p.get_mut("params"))
                .and_then(V::as_object_mut)
            {
                params.remove("force_size");
            }
        }
    }
    if n["widgets_values"]["video"] != before["video"] {
        reset_preview(n);
    }
    Ok(())
}
