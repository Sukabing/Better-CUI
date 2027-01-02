//! 端口使用节点正文左上角作为原点，Geometry 的矩形还包含上方 30 单位的标题。
//! 普通插槽与控件有不同的行距。这里的单位始终是世界坐标，不能提前乘 DPI。
use super::*;

const TITLE: f32 = 30.;
const SLOT: f32 = 20.;
const WIDGET: f32 = 24.;

/// LiteGraph 在鼠标按下时使用插槽矩形，落点则另有类型匹配和整节点回退。
/// 普通输入占满一行的高度，控件输入只有左边距可拖，不能抢走调数值的区域。
/// 这里只在缩放后的候选矩形内查 JSON，避免指针移动时遍历每个节点的输入表。
pub(super) fn pressed(port: &Port, node: &V, delta: Vec2, zoom: f32) -> bool {
    let half = SLOT * 0.5 * zoom;
    // 左上闭、右下开。相邻输入的公共边界只属于下一行。
    if !(-half..half).contains(&delta.y) {
        return false;
    }
    if port.out {
        return (-15. * zoom..15. * zoom).contains(&delta.x);
    }
    (-half..half).contains(&delta.x)
        && (delta.x < 5. * zoom || !node["inputs"][port.slot]["widget"].is_object())
}

/// 插件和旧图可以在端口上直接给出局部位置（数组或序列化的 TypedArray）。
/// 非法坐标回到自动布局，不能让无穷大进入曲线细分、画布范围或命中测试。
pub(super) fn explicit(port: &V) -> Option<Vec2> {
    let p = &port["pos"];
    let (x, y) = if p.is_object() {
        (p["0"].as_f64()?, p["1"].as_f64()?)
    } else {
        (p[0].as_f64()?, p[1].as_f64()?)
    };
    (x.abs().max(y.abs()) < 1e8).then(|| vec2(x as f32, y as f32))
}

pub(super) fn x(rect: Rect, out: bool) -> f32 {
    // LiteGraph 输出比完全镜像的位置向右一格。
    if out {
        rect.right() + 1. - SLOT * 0.5
    } else {
        rect.left() + SLOT * 0.5
    }
}

pub(super) fn socket_y(index: usize) -> f32 {
    TITLE + 0.7 * SLOT + SLOT * index as f32
}

/// rgthree 的单端口位于各边中点，向内缩进 5，右侧沿用 LiteGraph 的一格补偿。
pub(super) fn rg_route(n: &V, rect: Rect, out: bool) -> Pos2 {
    let sides = &n["properties"]["connections_layout"];
    let side = text(&sides[usize::from(out)]);
    match side {
        "Top" => pos2(rect.center().x, rect.top() + 5.),
        "Bottom" => pos2(rect.center().x, rect.bottom() - 5.),
        "Left" => pos2(rect.left() + 5., rect.center().y),
        side if side == "Right" || out => pos2(rect.right() - 4., rect.center().y),
        _ => pos2(rect.left() + 5., rect.center().y),
    }
}

/// 标准控件与定制插件共用同一份行基线供控件、接线和预览定位。
/// 自绘表单、触发词和时间线等有独立行高，仍由各自的布局管理器决定。
#[derive(Clone, Copy)]
pub(super) struct Rows {
    first: f32,
    step: f32,
}

impl Rows {
    pub(super) fn new(n: &V) -> Self {
        let count = list(&n["inputs"])
            .iter()
            .filter(|p| !p["widget"].is_object())
            .count()
            .max(list(&n["outputs"]).len()) as f32;
        // 已在原版画布核实控件占位和行高的内置节点。离线打开时也不能
        // 依赖 object_info 的可用性，避免连接前后同一条线突然移动。
        if matches!(
            text(&n["type"]),
            "EmptyImage"
                | "SolidMask"
                | "FeatherMask"
                | "ImageCompositeMasked"
                | "ImageScale"
                | "ImageScaleBy"
                | "EmptyLatentImage"
                | "EmptySD3LatentImage"
                | "KSampler"
                | "KSamplerAdvanced"
                | "CheckpointLoaderSimple"
                | "VAELoader"
                | "CLIPLoader"
                | "UNETLoader"
                | "CLIPTextEncode"
                | "LoraLoader"
                | "LoraLoaderModelOnly"
                | "LoadImage"
                | "SaveImage"
                | "RandomNoise"
                | "PrimitiveStringMultiline"
                | "PrimitiveString"
                | "PrimitiveInt"
                | "PrimitiveFloat"
                | "StringConcatenate"
                | "RegexReplace"
                | "ComfyMathExpression"
                | "ModelSamplingAuraFlow"
                | "VAEDecodeTiled"
                | "EmptyFlux2LatentImage"
                | "TextEncodeQwenImageEditPlus"
                | "TextGenerate"
                | "KSamplerSelect"
                | "ManualSigmas"
                | "ImageFromBatch"
                | "WanSoundImageToVideoExtend"
        ) || crate::graph::branch::active(n)
        {
            Self {
                first: TITLE + 16. + SLOT * count,
                step: WIDGET,
            }
        } else {
            Self {
                first: 45. + 22. * count,
                step: 22.,
            }
        }
    }

    pub(super) fn standard(self) -> bool {
        self.step == WIDGET
    }

    pub(super) fn y(self, row: usize) -> f32 {
        self.first + self.step * row as f32
    }

    /// 原版 customtext 先为单行控件预留空间，余量在所有文本框间均分。
    /// 首个端口中心位于行顶下方 10 单位，即使文本框高达数百单位也不垂直居中。
    /// 按控件名而非端口下标判定，TextGenerate 的动态分支端口和控件次序不同。
    pub(super) fn text_form(
        self,
        n: &V,
        fields: &[String],
        height: f32,
    ) -> Option<crate::multiline::Layout> {
        use crate::multiline::{Layout, Row};
        let inputs: &[&str] = match text(&n["type"]) {
            "StringConcatenate" => &["string_a", "string_b"],
            "RegexReplace" => &["string", "regex_pattern", "replace"],
            "ComfyMathExpression" => &["expression"],
            "TextEncodeQwenImageEditPlus" | "TextGenerate" => &["prompt"],
            _ => return None,
        };
        // 遇到不完整的老文件或插件覆盖同名节点时，保留通用表单处理。
        let values = &n["widgets_values"];
        for &name in inputs {
            let i = fields.iter().position(|k| k == name)?;
            let v = if values.is_object() {
                &values[name]
            } else {
                &values[i]
            };
            if !v.is_string() {
                return None;
            }
        }
        let first = self.first - 10.;
        let fixed = first + (fields.len() - inputs.len()) as f32 * WIDGET;
        let block = ((height - fixed) / inputs.len() as f32).max(50.);
        let mut y = self.first;
        let rows = fields
            .iter()
            .map(|k| {
                let multiline = inputs.contains(&k.as_str());
                let step = if multiline { block } else { WIDGET };
                // height 是可绘制区域。普通行与其他数字控件保持相同的高度。
                let row = Row {
                    hint: None,
                    y,
                    height: if multiline { step - 4. } else { 19. },
                };
                y += step;
                row
            })
            .collect();
        Some(Layout {
            rows,
            height: height.max(fixed + inputs.len() as f32 * 50.),
        })
    }

    /// 对标准控件补足最后一行的交互空间，不改动文件保存的尺寸。
    /// 自定义表单由现有 min_height 或多行编辑器处理。
    pub(super) fn minimum(self, n: &V, fields: &[String]) -> f32 {
        if self.step != WIDGET || fields.is_empty() {
            return 0.;
        }
        if matches!(
            text(&n["type"]),
            "CLIPTextEncode" | "PrimitiveStringMultiline"
        ) {
            // 单个无标签的文本框沿用独立的画布编辑器，最小高度与组合表单相同。
            return self.first - 10. + 50.;
        }
        let rows = if crate::graph::branch::active(n) {
            // 分支名数组与选择器一起序列化，画布上只占一个可见控件。
            1
        } else if n["type"] == "LoadImage" {
            2
        } else {
            fields.len()
        };
        self.y(rows - 1) + 12.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 参考数据由 Edge 对真实节点调用 getInputPos / getOutputPos 取得。
    /// 不把浏览器内部计算出的 widget.pos 注入 Rust，以免测试变成直接读答案。
    #[test]
    fn port_layout_original() -> anyhow::Result<()> {
        compare_ports(&V::Null)
    }

    /// 同一份保存的控件顺序分别走离线识别与已连接目录的路径。
    /// 后端声明只读测试服务导出的 JSON，测试本身不会访问服务。
    #[test]
    #[ignore = "需要隔离服务的节点目录"]
    fn port_layout_catalog() -> anyhow::Result<()> {
        let path = std::env::var("BETTER_CUI_PORT_CATALOG")?;
        let catalog = serde_json::from_slice(&std::fs::read(path)?)?;
        compare_ports(&catalog)
    }

    fn compare_ports(catalog: &V) -> anyhow::Result<()> {
        let samples: V =
            serde_json::from_str(include_str!("../../scripts/compat/port_layout.json"))?;
        let mut count = 0;
        for row in list(&samples) {
            let inputs = list(&row["inputs"])
                .iter()
                .map(|p| {
                    let mut v = json!({"name":p[0],"link":null});
                    if p[1] == true {
                        v["widget"] = json!({"name":p[0]});
                    }
                    v
                })
                .collect::<Vec<_>>();
            let outputs = list(&row["outputs"])
                .iter()
                .map(|p| json!({"name":p[0]}))
                .collect::<Vec<_>>();
            let values = list(&row["widgets"])
                .iter()
                .map(|k| match text(k) {
                    "control_after_generate" => json!("fixed"),
                    "sampling_mode" => json!("on"),
                    "prompt" | "text" | "expression" | "string" | "regex_pattern" | "replace"
                    | "string_a" | "string_b" | "delimiter" => json!(""),
                    "value" if row["type"] == "PrimitiveStringMultiline" => json!(""),
                    _ => json!(0),
                })
                .collect::<Vec<_>>();
            let mut doc = json!({"nodes":[{"id":1,"type":row["type"],"pos":[-57.5,33.25],"size":row["size"],"inputs":inputs,"outputs":outputs,"widgets_values":values}]});
            if !catalog.is_null() && row["type"] != "Reroute" {
                assert!(
                    catalog[text(&row["type"])].is_object(),
                    "目录缺少 {}",
                    row["type"]
                );
            }
            if !row["requested"].is_null() {
                doc["nodes"][0]["size"][1] = row["requested"].clone();
            }
            let layout = Geometry::new(&doc, catalog, &[]);
            if !row["requested"].is_null() {
                let height = num(&row["size"][1]) + TITLE;
                assert!(
                    (layout.rects[0].height() - height).abs() < 0.002,
                    "{}",
                    row["type"]
                );
                let expected = list(&row["rows"]);
                assert_eq!(
                    layout.widget_names[0].len(),
                    expected.len(),
                    "{}",
                    row["type"]
                );
                for (i, w) in expected.iter().enumerate() {
                    let y = layout
                        .forms
                        .get(&0)
                        .map_or_else(|| layout.widget_rows[0].y(i), |f| f.rows[i].y);
                    assert!(
                        (y - TITLE - 10. - num(&w[0])).abs() < 0.002,
                        "{} row={i} y={y}",
                        row["type"]
                    );
                    let after = if i + 1 == expected.len() {
                        height + 10.
                    } else {
                        layout.forms[&0].rows[i + 1].y
                    };
                    assert!((after - y - num(&w[1])).abs() < 0.002);
                }
            }
            for (out, key) in [(false, "inputs"), (true, "outputs")] {
                for (i, p) in list(&row[key]).iter().enumerate() {
                    let at = layout.socket_position(0, out, i).unwrap();
                    let k = if out { 1 } else { 2 };
                    let expected = pos2(-57.5 + num(&p[k]), 33.25 + num(&p[k + 1]));
                    assert!(
                        expected.distance(at) < 0.002,
                        "{} {key} {i} expected={expected:?} actual={at:?}",
                        row["type"]
                    );
                    count += 1;
                }
            }
        }
        assert_eq!(count, 312);
        println!(
            "port_layout_rust catalog={} nodes={} ports={count} positions=match",
            !catalog.is_null(),
            list(&samples).len()
        );
        Ok(())
    }

    /// 真实图的离线/目录对照。只检查当前图已经保存的端口，避免目录新版
    /// 新增的字段影响旧版数据统计。每个字段按名字找，不能用插槽顺序代替值序。
    #[test]
    #[ignore = "需要实际工作流和节点目录快照"]
    fn port_layout_local_text() -> anyhow::Result<()> {
        let catalog = crate::compat::read_catalog(&std::path::PathBuf::from(
            std::env::var_os("BETTER_CUI_PORT_CATALOG").unwrap(),
        ))?;
        let folder = std::env::var_os("BETTER_CUI_TEXT_WORKFLOWS").unwrap();
        let (mut total, mut ports, mut blocks) = (0, 0, 0);
        for item in std::fs::read_dir(folder)? {
            let file = item?.path();
            if !file
                .extension()
                .is_some_and(|v| v.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let doc = load(&file)?;
            let defs = subgraphs(&doc);
            for g in std::iter::once(&doc).chain(defs) {
                let offline = Geometry::new(g, &V::Null, defs);
                let online = Geometry::new(g, &catalog, defs);
                for (i, n) in list(&g["nodes"]).iter().enumerate() {
                    if collapsed(n)
                        || !matches!(
                            text(&n["type"]),
                            "PrimitiveStringMultiline"
                                | "CLIPTextEncode"
                                | "ComfyMathExpression"
                                | "StringConcatenate"
                                | "RegexReplace"
                                | "TextGenerate"
                                | "TextEncodeQwenImageEditPlus"
                        )
                    {
                        continue;
                    }
                    total += 1;
                    let expected = match text(&n["type"]) {
                        "PrimitiveStringMultiline" | "CLIPTextEncode" => 0,
                        "StringConcatenate" => 2,
                        "RegexReplace" => 3,
                        _ => 1,
                    };
                    for layout in [&offline, &online] {
                        let count = layout.forms.get(&i).map_or(0, |form| {
                            form.rows.iter().filter(|r| r.height > 19.).count()
                        });
                        assert_eq!(count, expected);
                    }
                    blocks += expected.max(1);
                    for (j, p) in list(&n["inputs"]).iter().enumerate() {
                        if !p["widget"].is_object() {
                            continue;
                        }
                        for layout in [&offline, &online] {
                            let at = layout.socket_position(i, false, j).unwrap();
                            assert!(layout.rects[i].contains(at));
                            let name = text(&p["widget"]["name"]);
                            let row = layout.widget_names[i]
                                .iter()
                                .position(|k| k == name)
                                .unwrap();
                            let y = layout.forms.get(&i).map_or_else(
                                || layout.widget_rows[i].y(row),
                                |form| form.rows[row].y,
                            );
                            assert!((at.y - layout.rects[i].top() - y).abs() < 0.01);
                        }
                        ports += 1;
                    }
                }
            }
        }
        assert!(total > 0 && ports > 0);
        println!(
            "port_layout_local_text nodes={total} blocks={blocks} saved_widget_ports={ports} offline_and_catalog=match_rows"
        );
        Ok(())
    }

    #[test]
    fn port_layout_explicit_slots_and_collapse() {
        let mut doc = json!({"nodes":[{"id":1,"type":"Custom","pos":[100,100],"size":[200,120],
            "inputs":[{"pos":[-8,5]},{},{"pos":[null,4]},{}],
            "outputs":[{},{"pos":{"0":160,"1":-7}},{},{"pos":[1e100,42]}]}]});
        let layout = Geometry::new(&doc, &V::Null, &[]);
        for (out, points) in [
            (
                false,
                [(92., 105.), (110., 114.), (110., 134.), (110., 154.)],
            ),
            (
                true,
                [(291., 114.), (260., 93.), (291., 134.), (291., 154.)],
            ),
        ] {
            for (i, (x, y)) in points.into_iter().enumerate() {
                assert_eq!(layout.socket_position(0, out, i), Some(pos2(x, y)));
            }
        }
        doc["nodes"][0]["flags"] = json!({"collapsed":true});
        doc["nodes"][0]["inputs"][0]["link"] = json!(1);
        let layout = Geometry::new(&doc, &V::Null, &[]);
        assert_eq!(layout.socket_position(0, false, 0), Some(pos2(100., 85.)));
    }
}
