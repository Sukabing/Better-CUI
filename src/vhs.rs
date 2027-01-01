//! VideoHelperSuite 的控件是按名字保存的，编码器子控件来自 format[1].formats，
//! 不遵循 ComfyUI V3 的点分命名。预览状态与私有字段保留在文件中，不进入 API。
pub(crate) mod batch;

use crate::{
    graph::{list, text},
    prompt,
};
use anyhow::{Result, ensure};
use serde_json::{Value as V, json};
use std::borrow::Cow;

pub const COMBINE: &str = "VHS_VideoCombine";
pub const LOAD: &str = "VHS_LoadVideo";

fn enabled(n: &V, m: &V) -> bool {
    matches!(text(&n["type"]), COMBINE | LOAD) && m["input"]["required"].is_object()
}
fn formats(m: &V) -> &V {
    &m["input"]["required"]["format"][1]["formats"]
}
fn selected<'a>(n: &'a V, m: &'a V) -> &'a str {
    let v = &n["widgets_values"];
    v["format"]
        .as_str()
        .or_else(|| v[3].as_str())
        .unwrap_or_else(|| text(&prompt::spec(m, "format")[0][0]))
}

/// 后端给出 [名称, 类型或选项, 配置]。只在属性面板或弹窗实际需要时复制成普通声明。
pub fn extra_specs(n: &V, m: &V) -> Vec<(String, V)> {
    if n["type"] != COMBINE {
        return vec![];
    }
    list(&formats(m)[selected(n, m)])
        .iter()
        .filter_map(|def| {
            let a = def.as_array()?;
            (a.len() >= 2).then(|| (text(&a[0]).to_owned(), V::Array(a[1..].to_vec())))
        })
        .collect()
}
pub fn names(n: &V, m: &V) -> Option<Vec<String>> {
    if batch::known(n, m) {
        return Some(vec![batch::FIELD.to_owned()]);
    }
    if !enabled(n, m) {
        return None;
    }
    let mut out = Vec::new();
    for (k, s) in prompt::fields(m) {
        if !prompt::widget(s) {
            continue;
        }
        out.push(k.clone());
        if k == "format" && n["type"] == COMBINE {
            for field in list(&formats(m)[selected(n, m)]) {
                if let Some(name) = field[0].as_str() {
                    out.push(name.into());
                }
            }
        }
    }
    Some(out)
}

/// 老版 LoadVideo 在第三项用一个 force_size 存两条边。未知字符串保留默认尺寸，
/// 不将后面的跳帧数量误用为高度。只在预览、编辑和编译的临时副本上做迁移。
fn legacy(n: &V) -> V {
    let values = &n["widgets_values"];
    let mut v = json!({});
    let keys = if n["type"] == COMBINE {
        [
            "frame_rate",
            "loop_count",
            "filename_prefix",
            "format",
            "pingpong",
            "save_output",
        ]
    } else {
        [
            "video",
            "force_rate",
            "force_size",
            "frame_load_cap",
            "skip_first_frames",
            "select_every_nth",
        ]
    };
    for (k, value) in keys.into_iter().zip(list(values)) {
        if k == "force_size" {
            if let Some((w, h)) = text(value).split_once('x') {
                v["custom_width"] = json!(w.parse::<u32>().unwrap_or_default());
                v["custom_height"] = json!(h.parse::<u32>().unwrap_or_default());
            }
        } else {
            v[k] = value.clone();
        }
    }
    v
}

/// 已存在的对象尽量直接借用，尤其是可能带有预览参数的节点。旧版对象的 save_image
/// 是现在的 save_output。字段不存在才取目录默认值，显式 false 和 0 均为有效选择。
pub fn effective<'a>(n: &'a V, m: &V, keys: &[String]) -> Option<Cow<'a, V>> {
    if batch::known(n, m) {
        return Some(batch::values(n).unwrap_or(Cow::Borrowed(&n["widgets_values"])));
    }
    if !enabled(n, m) {
        return None;
    }
    let mut v = if n["widgets_values"].is_object() {
        Cow::Borrowed(&n["widgets_values"])
    } else {
        Cow::Owned(legacy(n))
    };
    if n["type"] == COMBINE
        && v.get("save_output").is_none()
        && let Some(old) = v.get("save_image").cloned()
    {
        v.to_mut()["save_output"] = old;
    }
    let mut extra = None;
    for k in keys {
        if v.get(k).is_some() {
            continue;
        }
        let base = prompt::spec(m, k);
        let spec = if base.is_null() {
            let Some((_, spec)) = extra
                .get_or_insert_with(|| extra_specs(n, m))
                .iter()
                .find(|(name, _)| name == k)
            else {
                continue;
            };
            spec
        } else {
            base
        };
        v.to_mut()[k] = crate::dynamic::initial(spec);
    }
    Some(v)
}

/// 新建节点也必须使用字典，否则原插件重新打开时会把它当成旧六项数组。
pub fn initialize(n: &mut V, m: &V) {
    if batch::known(n, m) {
        n["widgets_values"] = json!({(batch::FIELD):n["widgets_values"][0],"count":0});
        return;
    }
    if !enabled(n, m) {
        return;
    }
    let values = list(&n["widgets_values"]);
    let fields = prompt::fields(m)
        .filter(|(_, s)| prompt::widget(s))
        .map(|(k, _)| k.clone());
    let map = fields.zip(values.iter().cloned()).collect();
    n["widgets_values"] = V::Object(map);
    if n["type"] == COMBINE {
        n["size"] = json!([434, 496]);
    }
}

/// 调用方只在成功后提交候选节点。改变格式时与上游一样重置新分支的默认值。
/// 删除端口之前校验所有已连接的插槽序号，避免外部 links 仍指向旧下标。
pub fn changed(n: &mut V, m: &V, old: &V) -> Result<()> {
    if batch::known(n, m) {
        return batch::changed(n, old);
    }
    if !enabled(n, m) {
        return Ok(());
    }
    if n["type"] == LOAD {
        if n["widgets_values"]["video"] != old["widgets_values"]["video"] {
            reset_preview(n);
        }
        return Ok(());
    }
    if selected(n, m) == selected(old, m) {
        return Ok(());
    }
    let extra = extra_specs(n, m);
    let all = |name: &str| {
        formats(m)
            .as_object()
            .into_iter()
            .flat_map(|map| map.values())
            .flat_map(list)
            .any(|field| field[0] == name)
    };
    let mut inputs = vec![];
    for (i, p) in list(&n["inputs"]).iter().enumerate() {
        let name = text(&p["name"]);
        let field = extra.iter().find(|(k, _)| k == name);
        let remove = field.is_none() && all(name) && p["widget"].is_object();
        ensure!(
            p["link"].is_null() || (!remove && inputs.len() == i),
            "请先断开受视频格式切换影响的输入连线"
        );
        if !remove {
            inputs.push(p.clone());
        }
    }
    for group in ["widgets_values", "widgets_values_named"] {
        if let Some(values) = n.get_mut(group).and_then(V::as_object_mut) {
            values.retain(|k, _| !all(k));
        }
    }
    for (k, s) in extra {
        let kind = if s[0].is_array() {
            "COMBO"
        } else {
            text(&s[0])
        };
        n["widgets_values"][&k] = crate::dynamic::initial(&s);
        if let Some(input) = inputs.iter_mut().find(|p| p["name"] == k) {
            ensure!(
                input["link"].is_null() || input["type"] == kind,
                "请先断开类型发生变化的视频格式输入"
            );
            input["type"] = json!(kind);
        } else {
            inputs.push(json!({"name":k,"type":kind,"widget":{"name":k},"link":null}));
        }
    }
    n["inputs"] = V::Array(inputs);
    // 离线重开没有后端目录，按原版控件顺序保存已知字段，附加元数据原样保留。
    let keys = names(n, m).unwrap_or_default();
    for group in ["widgets_values", "widgets_values_named"] {
        if let Some(values) = n.get_mut(group).and_then(V::as_object_mut) {
            let mut rest = std::mem::take(values);
            for key in &keys {
                if let Some(value) = rest.shift_remove(key) {
                    values.insert(key.clone(), value);
                }
            }
            values.append(&mut rest);
        }
    }
    Ok(())
}

/// 切换输入视频后不能继续指向旧文件，保留用户选择的隐藏、暂停等界面状态。
pub fn reset_preview(n: &mut V) {
    if n["type"] != LOAD {
        return;
    }
    for k in ["widgets_values", "widgets_values_named"] {
        if let Some(preview) = n
            .get_mut(k)
            .and_then(|v| v.get_mut("videopreview"))
            .and_then(V::as_object_mut)
        {
            preview.remove("params");
        }
    }
}

/// 原插件按 DOM 预览动态调整高度，已保存的 size 有时连最后两行控件都放不下。
/// 只改变显示与命中范围。只读打开、回放、导出 API 均不能修改文件中的尺寸。
pub fn min_height(n: &V, m: &V) -> f32 {
    if n["type"] != COMBINE {
        return 0.;
    }
    let slots = prompt::names(n, m)
        .iter()
        .filter(|k| !crate::extensions::hidden(k))
        .count();
    let offset = list(&n["inputs"])
        .iter()
        .filter(|p| !p["widget"].is_object())
        .count()
        .max(list(&n["outputs"]).len());
    182. + 22. * (offset + slots) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> V {
        json!({"output_node":true,"input":{"required":{"images":["IMAGE"],"frame_rate":["FLOAT",{"default":8}],"loop_count":["INT",{"default":0}],"filename_prefix":["STRING",{"default":"video"}],"format":[["image/gif","image/webp","video/h264-mp4"],{"formats":{"image/webp":[["lossless","BOOLEAN",{"default":true}]],"video/h264-mp4":[["pix_fmt",["yuv420p","yuv420p10le"]],["crf","INT",{"default":19}]]}}],"pingpong":["BOOLEAN",{"default":false}],"save_output":["BOOLEAN",{"default":true}]}},"output":["VHS_FILENAMES"]})
    }

    #[test]
    fn vhs_format_roundtrip_and_link_protection() {
        let m = schema();
        let mut n = prompt::create(COMBINE, &m, [0., 0.]);
        assert!(n["widgets_values"].is_object());
        n["widgets_values"]["videopreview"] = json!({"paused":true,"params":{"extra":42}});
        n["widgets_values"]["opaque"] = json!({"nested":0});
        n["widgets_values_named"] = n["widgets_values"].clone();
        let edit = |node: &V, format: &str| -> Result<V> {
            let mut next = node.clone();
            next["widgets_values"]["format"] = json!(format);
            changed(&mut next, &m, node)?;
            prompt::sync_named(&mut next, &m);
            Ok(next)
        };
        let mp4 = edit(&n, "video/h264-mp4").unwrap();
        let keys = prompt::names(&mp4, &m);
        assert_eq!(&keys[3..7], ["format", "pix_fmt", "crf", "pingpong"]);
        assert_eq!(mp4["widgets_values"]["pix_fmt"], "yuv420p");
        assert_eq!(mp4["widgets_values_named"]["crf"], 19);
        let mut connected = mp4.clone();
        let ports = connected["inputs"].as_array_mut().unwrap();
        ports.iter_mut().find(|p| p["name"] == "crf").unwrap()["link"] = json!(32);
        assert!(edit(&connected, "image/gif").is_err());
        let webp = edit(&mp4, "image/webp").unwrap();
        for k in ["widgets_values", "widgets_values_named"] {
            assert!(webp[k].get("crf").is_none() && webp[k].get("pix_fmt").is_none());
            assert_eq!(webp[k]["lossless"], true);
            assert_eq!(webp[k]["videopreview"], n[k]["videopreview"]);
            assert_eq!(webp[k]["opaque"], n[k]["opaque"]);
        }
        let mut doc = json!({"version":0.4,"links":[],"nodes":[{"id":1,"type":COMBINE,"inputs":[{"name":"images","type":"IMAGE","link":3}],"widgets_values":webp["widgets_values"]},{"id":2,"type":"Producer","inputs":[],"widgets_values":[]} ]});
        doc["links"] = json!([[3, 2, 0, 1, 0, "IMAGE"]]);
        doc["nodes"][0]["widgets_values"]["crf"] = json!(97);
        let api = prompt::compile(&doc, &json!({(COMBINE):m,"Producer":{"input":{}}})).unwrap();
        let inputs = &api["1"]["inputs"];
        assert_eq!(inputs["lossless"], true);
        for k in ["crf", "videopreview", "opaque"] {
            assert!(inputs.get(k).is_none());
        }
    }

    #[test]
    fn vhs_legacy_six_slots_and_missing_defaults() {
        let m = schema();
        let n = json!({"type":COMBINE,"widgets_values":[24,1,"clip","video/h264-mp4",true,false]});
        let before = n.clone();
        let v = prompt::effective_values(&n, &m, &prompt::names(&n, &m));
        assert_eq!(v["crf"], 19);
        assert_eq!(v["save_output"], false);
        assert_eq!(v["pingpong"], true);
        assert_eq!(n, before);
        let n = json!({"type":LOAD,"widgets_values":["test.mp4",12,"?x480",8,1,2]});
        let v = legacy(&n);
        assert_eq!(v["custom_width"], 0);
        assert_eq!(v["custom_height"], 480);
        assert_eq!(v["frame_load_cap"], 8);
        let n = json!({"type":COMBINE,"widgets_values":{"format":"image/webp","save_image":false}});
        let v = prompt::effective_values(&n, &m, &prompt::names(&n, &m));
        assert_eq!(v["lossless"], true);
        assert_eq!(v["save_output"], false);
    }
}
