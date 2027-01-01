//! H3 模型节点的离线表单和注意力层预览。这里不加载任何模型，也不在
//! 渲染进程中执行显存管理。连接后端时以实时目录为准，保存只改用户编辑的控件。
use crate::{
    graph::{list, text},
    prompt,
};
use serde_json::Value as V;
use std::sync::LazyLock;

pub const SOL: &str = "MiniMaxH3MemoryEfficientSolAttentionPatch";
const FUSED: &str = "MiniMaxH3FusedModulation";
const CHUNK: &str = "MiniMaxH3ChunkFeedForward";
const SPECTRUM: &str = "SpectrumApplyMiniMaxH3";
const MEMORY: &str = "ReservedVRAMSetter";
const CLIP: &str = "CLIPLoaderGGUF";
pub const MANIFEST: &str = "H3ConcatManifest";

/// 默认节点保留全部源文件。只有配对后端显式声明能力且报告是唯一的直连
/// 消费关系时才保留原图的清理请求。最终文件归属与发布状态仍由后端核验。
pub(crate) fn check_manifest(api: &V, meta: &V, id: &str) -> anyhow::Result<()> {
    use anyhow::ensure;
    let input = &api[id]["inputs"];
    ensure!(
        input["skip_signature_check"] == false,
        "#{id} 兼容拼接不允许跳过流参数检查"
    );
    if input["delete_sources"] == false {
        return Ok(());
    }
    ensure!(
        input["delete_sources"] == true
            && prompt::spec(meta, "delete_sources")[1]["better_cui_director"] == 1,
        "#{id} 当前兼容拼接要求关闭删源，请核对参数或创建兼容副本"
    );
    let after = &input["after"];
    let source = text(&after[0]);
    let upstream = &api[source];
    ensure!(
        input["verify"] == true
            && input["manifest_path"] == ""
            && input["manifest_json"] == ""
            && matches!(
                input["segment_dir"].as_str(),
                Some("" | "minimax_seg_export" | "minimax_seg_export/latest")
            )
            && !source.is_empty()
            && list(after).len() == 2
            && after[1] == 5
            && upstream["class_type"] == crate::director::CLASS,
        "#{id} 清理只适用于本次导演报告，请直连 report、留空清单并开启逐帧验证"
    );
    let uses = api
        .as_object()
        .into_iter()
        .flatten()
        .flat_map(|(_, n)| n["inputs"].as_object().into_iter().flatten())
        .filter(|(_, value)| *value == after)
        .count();
    ensure!(uses == 1, "#{id} 其他节点也在使用导演报告，请保留分段");
    let data =
        serde_json::from_str::<V>(text(&upstream["inputs"]["timeline_data"])).unwrap_or_default();
    ensure!(
        data["output"]["exportMode"] == "segments"
            && data["runSelectEnabled"] != true
            && data["run_select_enabled"] != true,
        "#{id} 清理要求导演完整分段导出，请核对时间线并关闭选择运行"
    );
    Ok(())
}

#[test]
fn only_paired_full_director_may_clean_its_own_segments() {
    use serde_json::json;
    let meta =
        json!({"input":{"required":{"delete_sources":["BOOLEAN",{"better_cui_director":1}]}}});
    let api = json!({
        "d":{"class_type":crate::director::CLASS,"inputs":{"timeline_data":r#"{"output":{"exportMode":"segments"}}"#}},
        "c":{"inputs":{"delete_sources":true,"after":["d",5],"verify":true,"skip_signature_check":false,
             "manifest_path":"","manifest_json":"","segment_dir":"minimax_seg_export/latest"}}
    });
    assert!(check_manifest(&api, &meta, "c").is_ok());
    assert!(check_manifest(&api, &V::Null, "c").is_err());
    for (pointer, value) in [
        ("/c/inputs/verify", json!(false)),
        ("/c/inputs/skip_signature_check", json!(true)),
        ("/c/inputs/delete_sources", json!(["d", 0])),
        ("/c/inputs/manifest_json", json!("{}")),
        ("/c/inputs/after/1", json!(0)),
        ("/d/class_type", json!("FakeDirector")),
        (
            "/d/inputs/timeline_data",
            json!(r#"{"output":{"exportMode":"segments"},"runSelectEnabled":true}"#),
        ),
        ("/d/inputs/timeline_data", json!(["x", 0])),
    ] {
        let mut bad = api.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(check_manifest(&bad, &meta, "c").is_err(), "{pointer}");
    }
    let mut shared = api;
    shared["other"] = json!({"inputs":{"report":["d",5]}});
    assert!(check_manifest(&shared, &meta, "c").is_err());
}

// 来源为 scripts/compat/stage_h3.py 固定的六份节点声明。clip_name 选项
// 取决于服务端文件系统，离线留空，绝不在本机枚举或打开远端路径。
static META: LazyLock<V> =
    LazyLock::new(|| serde_json::from_str(include_str!("h3.json")).expect("已核对的 H3 控件声明"));

pub fn supported(class: &str) -> bool {
    matches!(class, SOL | FUSED | CHUNK | SPECTRUM | MEMORY | CLIP)
}

/// 旧版可能只提供位置数组，重存也可能仅保留有线的 widget 端口。
/// 对有具名副本的布局核对完整键集合，对残留端口核对相对顺序。
pub fn offline(n: &V) -> Option<&'static V> {
    let class = text(&n["type"]);
    if !supported(class) {
        return None;
    }
    let m = &META[class];
    let v = n["widgets_values"].as_array()?;
    let keys = prompt::names(n, m);
    if keys.len() != v.len() || (class == MEMORY && keys.len() != 6) {
        return None;
    }
    if let Some(map) = n["widgets_values_named"].as_object()
        && !map.is_empty()
        && (map.len() != keys.len() || !keys.iter().all(|k| map.contains_key(k)))
    {
        return None;
    }
    let mut order = keys.iter();
    for port in list(&n["inputs"])
        .iter()
        .filter_map(|p| p["widget"]["name"].as_str())
    {
        order.find(|k| *k == port)?;
    }
    for (k, x) in keys.iter().zip(v) {
        let s = prompt::spec(m, k);
        let ok = match text(&s[0]) {
            "BOOLEAN" => x.is_boolean(),
            "INT" => x.is_i64() || x.is_u64(),
            "FLOAT" => x.is_number(),
            // 原版空模型目录下的新节点保留 null，仍然占据第一个下拉框位置。
            "COMBO" if class == CLIP && k == "clip_name" => x.is_string() || x.is_null(),
            "STRING" | "COMBO" => x.is_string(),
            _ => (s[0].is_array() || k == "control_after_generate") && x.is_string(),
        };
        if !ok {
            return None;
        }
    }
    Some(m)
}

pub fn footer(class: &str) -> bool {
    supported(class) || class == MANIFEST
}

/// 只解释本地值。上游直连时没有执行值，不能把灰色备用控件当成运行结果。
pub fn hint(n: &V, keys: &[String], values: &V) -> Option<(&'static str, bool)> {
    let class = text(&n["type"]);
    if !footer(class) {
        return None;
    }
    let get = |k| crate::controls::local(n, keys, values, k);
    if class == MANIFEST {
        // 私有节点没有可核对的插件实现。仅报告实际字段，不推断执行顺序或自动改值。
        return match get("delete_sources").and_then(V::as_bool) {
            Some(true) => Some(("已勾选删除源文件 · 运行前核对", true)),
            _ => None,
        };
    }
    if class == CLIP {
        return Some(("模型文件由后端提供", false));
    }
    if class == MEMORY {
        return Some(
            match (
                get("mode").and_then(V::as_str),
                get("clean_gpu_before").and_then(V::as_bool),
            ) {
                (Some("auto"), Some(true)) => ("后端自动预留 · 执行前清理显存", true),
                (Some("manual"), Some(true)) => ("后端手动预留 · 执行前清理显存", true),
                (_, Some(false)) => ("预留量仅作用于后端", false),
                _ => ("显存参数由上游提供", false),
            },
        );
    }
    let remote = match get("enabled").and_then(V::as_bool) {
        Some(false) => return Some(("补丁关闭 · 原样传递模型", false)),
        Some(true) => false,
        None => true,
    };
    if class == SOL
        && let Some(raw) = get("dense_blocks").and_then(V::as_str)
        && !raw.is_empty()
        && dense(raw, 50).is_err()
    {
        return Some(("密集层范围需核对 · 打开属性查看", true));
    }
    if remote {
        return Some(("启用状态由上游决定", false));
    }
    Some(match class {
        FUSED => ("融合调制已启用", false),
        CHUNK if get("chunks").is_some_and(|x| x == 1) => ("分块数为 1 · 原样传递模型", false),
        CHUNK => ("按最小词元数启用前馈分块", false),
        SPECTRUM if get("history_storage").is_some_and(|x| x == "vram") => {
            ("历史缓存使用后端显存", true)
        }
        SPECTRUM if get("history_storage").is_some_and(|x| x == "system_ram") => {
            ("历史缓存使用系统内存", false)
        }
        SPECTRUM => ("历史缓存位置由上游决定", false),
        SOL => ("密集注意力层 · 在属性中预览", false),
        _ => return None,
    })
}

/// 与 Sol-Attn 的 _parse_dense_blocks 对照。只去掉普通空格，保留负号。
/// 在解析长整数时饱和到区间之外，先裁剪再填充，避免按用户输入的跨度分配内存。
pub fn dense(raw: &str, count: usize) -> Result<Vec<bool>, usize> {
    if raw.len() > 16384 || !(1..=256).contains(&count) {
        return Err(0);
    }
    let mut result = vec![false; count];
    let num = |s: &str| -> Option<i32> {
        let digits = s.strip_prefix('-').unwrap_or(s);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n = digits
            .bytes()
            .fold(0i32, |v, b| (v * 10 + i32::from(b - b'0')).min(10000));
        Some(if s.starts_with('-') && n != 0 {
            count as i32 - n
        } else {
            n
        })
    };
    for (i, s) in raw.replace(' ', "").split(',').enumerate() {
        if s.is_empty() {
            continue;
        }
        let split = s
            .bytes()
            .enumerate()
            .skip(1)
            .find_map(|(j, b)| (b == b'-').then_some(j));
        let (a, b) = split.map_or((s, s), |j| (&s[..j], &s[j + 1..]));
        let a = num(a).ok_or(i + 1)?;
        let b = num(b).ok_or(i + 1)?;
        let lo = a.min(b).clamp(0, count as i32) as usize;
        let hi = (a.max(b) + 1).clamp(0, count as i32) as usize;
        result[lo..hi].fill(true);
    }
    Ok(result)
}

/// 保留相对范围和原始空格。图例仅预览，改变层数不应写入工作流或撤销栈。
pub fn preview(ui: &mut egui::Ui, raw: &str) {
    let id = ui.scope_id().with("h3-layer-count");
    let mut count = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or(50);
    ui.horizontal(|ui| {
        ui.label("预览层数");
        if ui
            .add(egui::DragValue::new(&mut count).range(1..=256))
            .changed()
        {
            ui.data_mut(|d| d.insert_temp(id, count));
        }
        ui.weak("按模型调整");
    });
    let mask = match dense(raw, count) {
        Ok(m) => m,
        Err(i) => {
            let reason = if i == 0 {
                "内容过长，跳过预览".into()
            } else {
                format!("第 {i} 项格式有误，例如 0-3, -2--1")
            };
            ui.colored_label(egui::Color32::LIGHT_YELLOW, reason);
            return;
        }
    };
    let selected = mask.iter().filter(|x| **x).count();
    ui.weak(format!(
        "密集注意力 {selected} / {count} 层 · -1 为最后一层"
    ));
    let cols = ((ui.available_width() / 15.).floor() as usize).clamp(1, 25);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(cols as f32 * 15., count.div_ceil(cols) as f32 * 15.),
        egui::Sense::hover(),
    );
    for (i, &on) in mask.iter().enumerate() {
        let pos = rect.min + egui::vec2((i % cols) as f32 * 15., (i / cols) as f32 * 15.);
        let cell = egui::Rect::from_min_size(pos, egui::vec2(13., 13.));
        ui.painter().rect_filled(
            cell,
            2.,
            if on {
                crate::canvas::BLUE
            } else {
                egui::Color32::from_rgb(62, 69, 81)
            },
        );
        if response.hover_pos().is_some_and(|p| cell.contains(p)) {
            response.clone().on_hover_text(format!(
                "第 {i} 层  ·  {}",
                if on { "密集注意力" } else { "未指定" }
            ));
        }
    }
}
