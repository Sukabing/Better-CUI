//! VHS_BatchManager 只显示 frames_per_batch。count 是前端随请求发送、在入队后
//! 自增的隐藏控件。后端续批时另写 requeue，不能把它带进下一次独立提交。
use crate::{graph::list, prompt};
use anyhow::{Result, ensure};
use serde_json::{Value as V, json};
use std::borrow::Cow;

pub const CLASS: &str = "VHS_BatchManager";
pub const FIELD: &str = "frames_per_batch";
const INVALID: &str = "VHS 批次控件格式异常，请核对每批帧数和隐藏计数";

/// 后端若已将 count 等参数声明为普通控件，交回通用处理，不能替它自动计数。
pub fn known(n: &V, meta: &V) -> bool {
    n["type"] == CLASS
        && n["properties"]["better_cui_api_placeholder"] != true
        && (meta.is_null()
            || (prompt::fields(meta).count() == 1
                && meta["input"]["required"][FIELD][0] == "INT"
                && prompt::widget(prompt::spec(meta, FIELD))
                && matches!(list(&meta["output"]), [ty] if ty == CLASS)))
}

/// 原版保存对象。旧客户端只写一个帧数的位置数组，具名副本可能另存了计数。
pub fn values(n: &V) -> Result<Cow<'_, V>, &'static str> {
    let raw = &n["widgets_values"];
    let named = &n["widgets_values_named"];
    let mut v = if raw.is_object() {
        Cow::Borrowed(raw)
    } else {
        let a = list(raw);
        if !(1..=2).contains(&a.len()) || named.get(FIELD).is_some_and(|v| v != &a[0]) {
            return Err(INVALID);
        }
        let mut fields = json!({(FIELD):a[0]});
        if let Some(count) = a.get(1) {
            fields["count"] = count.clone();
        }
        Cow::Owned(fields)
    };
    let mut linked = false;
    for p in list(&n["inputs"]).iter().filter(|p| !p["link"].is_null()) {
        if p["name"] != FIELD || linked {
            return Err(INVALID);
        }
        linked = true;
    }
    if !linked && v[FIELD].as_u64().is_none_or(|frames| frames == 0) {
        return Err(INVALID);
    }
    if v.get("count").is_none() {
        v.to_mut()["count"] = named.get("count").cloned().unwrap_or(json!(0));
    }
    if !v["count"].is_u64() || named.get("count").is_some_and(|count| count != &v["count"]) {
        return Err(INVALID);
    }
    Ok(v)
}

pub fn changed(n: &mut V, old: &V) -> Result<()> {
    values(old).map_err(anyhow::Error::msg)?;
    if let Cow::Owned(fields) = values(n).map_err(anyhow::Error::msg)? {
        n["widgets_values"] = fields;
    }
    Ok(())
}

/// 普通控件和帧数连线由导入器按目录还原。历史任务可能保存了后端的续批编号，
/// 仅在画布中留档，未知 API 字段仍按不兼容处理。
pub fn restore(n: &mut V, input: &V) -> Result<()> {
    for (name, value) in input.as_object().into_iter().flatten() {
        if name == FIELD {
            continue;
        }
        ensure!(
            matches!(name.as_str(), "count" | "requeue") && value.is_u64(),
            "无法恢复 VHS 批次输入 {name}，请核对插件版本"
        );
        n["widgets_values"][name] = value.clone();
    }
    Ok(())
}

/// 仅在后端确认接收任务后，由提交快照调用。共享子图的一个节点只处理一次。
pub fn advance(n: &mut V) -> bool {
    let Ok(fields) = values(n) else { return false };
    let Some(next) = fields["count"].as_u64().and_then(|v| v.checked_add(1)) else {
        return false;
    };
    if let Cow::Owned(fields) = fields {
        n["widgets_values"] = fields;
    }
    n["widgets_values"]["count"] = json!(next);
    if n["widgets_values_named"].is_object() {
        n["widgets_values_named"]["count"] = json!(next);
    }
    true
}
