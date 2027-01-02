//! 节点缩放只在拖动开始时读取一次布局。后续每帧以同一组边界重新计算，
//! 这样在最小尺寸处折返、切换 Shift 或跳帧时，边框始终跟随指针。
use super::*;
use crate::layout::grid::round;

#[derive(Clone, Copy)]
pub(super) struct Corner {
    west: bool,
    north: bool,
}

impl Corner {
    /// 四个角均为 15 个世界单位的方形热区，右、下边界不含在内。
    /// 老分线节点高度可能不足 30，交叠区域与原版一样先判断上方。
    pub(super) fn hit(node: &V, rect: Rect, at: Pos2, zoom: f32) -> Option<Self> {
        if collapsed(node)
            || pinned(node)
            || node["resizable"] == false
            || !rect.contains(at)
            || at.x >= rect.right()
            || at.y >= rect.bottom()
        {
            return None;
        }
        let size = 15. * zoom;
        let west = at.x < rect.left() + size;
        let north = at.y < rect.top() + size;
        if (!west && at.x < rect.right() - size) || (!north && at.y < rect.bottom() - size) {
            return None;
        }
        Some(Self { west, north })
    }

    pub(super) fn cursor(self) -> egui::CursorIcon {
        if self.west == self.north {
            egui::CursorIcon::ResizeNwSe
        } else {
            egui::CursorIcon::ResizeNeSw
        }
    }
}

fn label_width(port: &V) -> f32 {
    let label = ["label", "localized_name", "name"]
        .into_iter()
        .map(|k| text(&port[k]))
        .find(|v| !v.is_empty())
        .unwrap_or("");
    fold::measure(label, 12.)
}

/// 仅对具有已知控件高度的节点应用通用尺寸公式。
fn standard(n: &V) -> bool {
    let class = text(&n["type"]);
    slots::Rows::new(n).standard()
        || matches!(
            class,
            "PreviewImage"
                | "ImageBatch"
                | "SplitImageWithAlpha"
                | "VAEDecode"
                | "VAEEncode"
                | "ConditioningCombine"
                | "PreviewAny"
                | "BasicGuider"
                | "SamplerCustomAdvanced"
                | "GetImageSize"
                | "Note"
                | "MarkdownNote"
        )
}

/// 计算正文下限，不含 30 单位标题。拖动或显式适应内容时使用 computeSize，
/// 浏览旧文件时保留已有宽高。定制插件的最小高度继续由专用布局提供。
fn minimum(n: &V, meta: &V, title: &str, keys: &[String]) -> Vec2 {
    let class = text(&n["type"]);
    if class == "Reroute" {
        return vec2(75., 26.);
    }
    if !standard(n) {
        let mut min = crate::vhs::min_height(n, meta)
            .max(36.)
            .max(crate::controls::min_height(n, meta));
        if crate::kj::multi(class) {
            min = min.max(crate::kj::min_height(n, meta));
        }
        if let Some(form) = crate::multiline::Layout::read(n, meta, 0.) {
            min = min.max(form.height - 30.);
        }
        return vec2(96., min);
    }
    let outputs = list(&n["outputs"]);
    let mut input = 0_f32;
    let mut widget = 0_f32;
    let mut rows = 0;
    for port in list(&n["inputs"]) {
        if port["widget"].is_object() {
            widget = widget.max(label_width(port));
        } else {
            input = input.max(label_width(port));
            rows += 1;
        }
    }
    let output = outputs.iter().map(label_width).fold(0_f32, f32::max);
    let sockets = rows.max(outputs.len()).max(1);
    let mut height = 6. + 20. * sockets as f32;
    // 多行输入至少占 50+4，普通行占 20+4。上传及文本预览有独立按钮和预览区。
    let count = match class {
        "LoadImage" | "PreviewAny" => 2,
        _ => keys.len(),
    };
    if count > 0 {
        let blocks = match class {
            "RegexReplace" => 3,
            "StringConcatenate" => 2,
            "CLIPTextEncode"
            | "PrimitiveStringMultiline"
            | "ComfyMathExpression"
            | "TextGenerate"
            | "TextEncodeQwenImageEditPlus"
            | "Note"
            | "MarkdownNote" => 1,
            _ => 0,
        };
        // 折叠时控件依旧存在，但所有行都不可见。只计控件区留白和正常端口，
        // 不把折叠标题的绘制宽度当成未来展开的节点宽度。
        height += if collapsed(n) {
            widget = 0.;
            8.
        } else {
            match class {
                "PreviewAny" => 96.,
                _ => 8. + 24. * count as f32 + 30. * blocks as f32,
            }
        };
    }
    // 控件名称右侧需容纳数值、箭头和边距。普通输入输出同时有文字时额外留缝。
    let width = (if count > 0 { 210_f32 } else { 140. })
        .max(input + output + 40. + if input > 0. && output > 0. { 5. } else { 0. })
        .max(widget + 104.)
        .max(fold::measure(title, 14.) + 39.9);
    vec2(width, height)
}

/// 批量适应内容也能调整折叠节点。它们在本帧的绘制缓存中没有控件，
/// 所以显式操作需要从文档和目录重新读取键序。
pub(crate) fn fit_size(n: &V, catalog: &V, defs: &[V]) -> [f32; 2] {
    if rg_route::compact(n, catalog) {
        return rg_route::size(n);
    }
    let meta = crate::controls::editor_meta(n, catalog);
    let name = instance_title(n, defs).unwrap_or_else(|| title(n, meta));
    let keys = defs
        .iter()
        .find(|d| d["id"] == n["type"])
        .map_or_else(|| prompt::names(n, meta), |d| prompt::instance_names(d, n));
    let mut size = minimum(n, meta, name, &keys);
    if n["type"] != "Reroute" && !standard(n) {
        // 自绘插件没有统一的 computeSize。保留已保存的宽度和专用下限，
        // 避免一次多选操作把时间线等复杂面板缩成狭窄的拖动热区。
        let [w, h] = crate::board::size(n);
        size = size.max(vec2(w, h));
    }
    [size.x, size.y]
}

#[derive(Clone, Copy)]
pub(super) struct Hold {
    pub index: usize,
    pub corner: Corner,
    pub edited: bool,
    start: Pos2,
    origin: Pos2,
    size: Vec2,
    minimum: Vec2,
}

impl Hold {
    pub(super) fn begin(
        index: usize,
        corner: Corner,
        start: Pos2,
        node: &V,
        layout: &Geometry,
        catalog: &V,
    ) -> Self {
        let [x, y] = pair(&node["pos"]);
        let meta = crate::controls::editor_meta(node, catalog);
        let label = layout
            .instance_titles
            .get(&index)
            .map_or_else(|| title(node, meta), String::as_str);
        // 预览或多行控件可能扩展了显示区域。从可见边缘起拖不能跳回文件的旧尺寸。
        let rg = rg_route::compact(node, catalog);
        let header = if rg || node["type"] == "Reroute" {
            0.
        } else {
            30.
        };
        Self {
            index,
            corner,
            edited: false,
            start,
            origin: pos2(x, y),
            size: layout.rects[index].size() - vec2(0., header),
            minimum: if rg {
                vec2(20., 20.)
            } else {
                minimum(node, meta, label, &layout.widget_names[index])
            },
        }
    }

    pub(super) fn next(self, cursor: Pos2, snap: Option<f32>) -> Option<(Pos2, Vec2)> {
        let delta = cursor - self.start;
        let Corner { west, north } = self.corner;
        let mut pos = self.origin;
        if west {
            pos.x += delta.x;
        }
        if north {
            pos.y += delta.y;
        }
        // 从左边或上边调整时，原版先将原点的两个分量吸附，再基于新的
        // 原点计算宽高。右下角拖动仅将尺寸取整，不移动原点。
        if let Some(step) = snap
            && (west || north)
        {
            pos = pos2(round(pos.x, step), round(pos.y, step));
        }
        let far = self.origin + self.size;
        let mut size = vec2(
            if west {
                far.x - pos.x
            } else {
                self.size.x + delta.x
            },
            if north {
                far.y - pos.y
            } else {
                self.size.y + delta.y
            },
        );
        let mut min = self.minimum;
        if let Some(step) = snap {
            size = vec2(round(size.x, step), round(size.y, step));
            min = vec2((min.x / step).ceil(), (min.y / step).ceil()) * step;
        }
        if west && size.x < min.x {
            pos.x = far.x - min.x;
        }
        if north && size.y < min.y {
            pos.y = far.y - min.y;
        }
        size = size.max(min);
        (pos.is_finite()
            && size.is_finite()
            && pos.x.abs().max(pos.y.abs()).max(size.x).max(size.y) < 1e8)
            .then_some((pos, size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 输入只使用原版的名称、端口结构和控件键序。最小尺寸由 Rust 独立计算。
    #[test]
    fn node_resize_minimum() -> anyhow::Result<()> {
        let ports: V = serde_json::from_str(include_str!("../../scripts/compat/port_layout.json"))?;
        let reference: V =
            serde_json::from_str(include_str!("../../scripts/compat/node_resize.json"))?;
        let fit: V = serde_json::from_str(include_str!("../../scripts/compat/fit_layout.json"))?;
        let mut wrong = vec![];
        for item in list(&reference["minimum"]) {
            let row = list(&ports).iter().find(|r| r["type"] == item[0]).unwrap();
            let mut n = json!({"type":item[0]});
            for (key, col) in [("inputs", 3), ("outputs", 4)] {
                let fields = list(&row[key]);
                assert_eq!(fields.len(), list(&item[col]).len());
                let entries=fields.iter().enumerate().map(|(i,p)|{
                    let mut port=json!({"name":p[0],"label":item[col][i][0],"localized_name":item[col][i][1]});
                    if key=="inputs" && p[1]==true {port["widget"]=json!({"name":p[0]});}
                    port
                }).collect::<Vec<_>>();
                n[key] = json!(entries);
            }
            let fields: Vec<String> = serde_json::from_value(row["widgets"].clone())?;
            for state in 0..2 {
                n["flags"] = json!({"collapsed":state==1});
                let sample = list(&fit["matrix"][state])
                    .iter()
                    .find(|r| r[0] == item[0])
                    .unwrap();
                let size = minimum(&n, &V::Null, title(&n, &V::Null), &fields);
                let expected = vec2(num(&sample[1]), num(&sample[2]));
                if (size - expected).length() > 0.002 {
                    wrong.push((text(&item[0]), size, expected));
                }
            }
            n["flags"] = json!({});
            let size = minimum(&n, &V::Null, title(&n, &V::Null), &fields);
            let expected = vec2(num(&item[1]), num(&item[2]));
            if (size - expected).length() > 0.002 {
                wrong.push((text(&item[0]), size, expected));
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
        assert_eq!(list(&reference["minimum"]).len(), 46);
        println!("node_resize_minimum classes=46 fit_command=92 geometry=match");
        Ok(())
    }
}
