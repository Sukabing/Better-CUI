//! 图库插件的前端控件不在普通 /object_info 输入中。画布只呈现工作流中
//! 已保存的选图，绝不在打开、预览、编辑或重新排版时请求外部地址。
pub(crate) mod conversion;
pub(crate) mod draw;
mod filter;
pub mod picker;
mod posts;
mod settings;
mod suggest;
pub(crate) mod worker;
use crate::graph::*;
use anyhow::{Context, Result, ensure};
use egui::{Align2, Color32 as C, Painter, Rect, Ui, vec2};
use serde_json::{Value as V, json};

pub const CLASS: &str = "DanbooruGalleryNode";
const BASIC: [&str; 3] = ["selection_data", "filter_data", "danbooru_gallery_widget"];
const EXTENDED: [&str; 11] = [
    "random_mode",
    "random_count",
    "seed",
    "control_after_generate",
    "selection_data",
    "filter_data",
    "search_query",
    "search_rating",
    "search_categories",
    "source",
    "danbooru_gallery_widget",
];
pub const MISMATCH: &str =
    "后端仅支持固定列表。根画布可尝试 Ctrl+Enter 临时抽取，或使用匹配的随机版插件。";

/// 原版 DOM 节点新建时高 938。部分旧文件保存了超过百万像素的高度，
/// 全图缩放后连标题都不可见。只修正该类的异常值，保留原始 JSON，
/// 第一次手动拖动右下角才按实际可见尺寸写回；其他节点不受影响。
pub fn size(n: &V) -> [f32; 2] {
    let [w, h] = pair(&n["size"]);
    if n["type"] == CLASS && h > 65536. {
        [w, 938.]
    } else {
        [w, h]
    }
}

pub fn names(n: &V) -> Option<Vec<String>> {
    let values = list(&n["widgets_values"]);
    let keys = match values.len() {
        2 | 3 if values[0].is_string() && values[1].is_string() => &BASIC[..values.len()],
        11 if values[0].is_boolean()
            && values[1].is_number()
            && values[2].is_number()
            && values[4].is_string()
            && values[5].is_string()
            && (n["widgets_values_named"].get("selection_data").is_some()
                || list(&n["inputs"])
                    .iter()
                    .any(|p| p["name"] == "random_mode")) =>
        {
            &EXTENDED[..]
        }
        _ => return None,
    };
    Some(keys.iter().map(|k| k.to_string()).collect())
}

fn hidden(meta: &V) -> bool {
    meta["input"]["hidden"]["selection_data"][0] == "STRING"
}
pub fn initialize(n: &mut V, m: &V) {
    // 基础版只有隐藏控件，随机版先由通用创建器读取后端声明的默认值。
    if hidden(m) && list(&n["widgets_values"]).is_empty() {
        n["widgets_values"] = json!([
            "{}",
            r#"{"startTime":null,"endTime":null,"startPage":null}"#,
            ""
        ]);
        n["size"] = json!([780, 938]);
    } else {
        conversion::initialize_extended(n, m);
    }
}

fn decode(raw: &V) -> Result<V> {
    let mut parsed: V = serde_json::from_str(raw.as_str().context("选图数据不是字符串")?)
        .context("无法解析已保存的选图 JSON")?;
    ensure!(parsed.is_object(), "选图数据应为对象");
    if parsed.get("selections").is_none() {
        parsed["selections"] = json!([]);
    }
    ensure!(
        parsed["selections"].is_array()
            && list(&parsed["selections"])
                .iter()
                .all(|item| item.is_object()
                    && (item.get("prompt").is_none() || item["prompt"].is_string())),
        "选图列表或提示词格式无效"
    );
    Ok(parsed)
}

pub(crate) const INVALID_MODE: &str =
    "图库 random_mode 被选图文本覆盖，请在属性中重新选择随机或固定模式";

/// 部分旧图库在排队时把带 selections 的临时数据同时写入第一个控件
/// 及其具名副本。只对两个副本都能确认的扩展版提供修复，避免误改固定版
/// 第一项本来就合法的选图列表。当前列表仍在第 5 项，绝不从文本猜测布尔值。
pub(crate) fn invalid_mode(n: &V) -> bool {
    if n["type"] != CLASS {
        return false;
    }
    let v = list(&n["widgets_values"]);
    let named = &n["widgets_values_named"];
    v.len() == EXTENDED.len()
        && v[0]
            .as_str()
            .is_some_and(|s| s.trim_start().starts_with('{') && s.contains("\"selections\""))
        && v[1].is_number()
        && v[2].is_number()
        && v[3..].iter().all(V::is_string)
        && EXTENDED.iter().zip(v).all(|(k, value)| named[*k] == *value)
}

pub(crate) const PARTIAL: &str =
    "图库的随机控件声明不完整或类型不匹配，请核对 random_mode、random_count 和 seed";

/// 只有三项都缺席才属于固定版。半套声明不允许用固定版临时抽取来绕过。
pub(crate) fn partial_catalog(n: &V, m: &V) -> bool {
    if n["type"] != CLASS || !m.is_object() {
        return false;
    }
    let fields = [
        ("random_mode", "BOOLEAN"),
        ("random_count", "INT"),
        ("seed", "INT"),
    ];
    fields
        .iter()
        .any(|(k, _)| !crate::prompt::spec(m, k).is_null())
        && fields.iter().any(|(k, t)| {
            let s = crate::prompt::spec(m, k);
            s[0] != *t || !crate::prompt::widget(s)
        })
}

pub fn mismatch(n: &V, m: &V) -> bool {
    n["type"] == CLASS
        && m.is_object()
        && !partial_catalog(n, m)
        && crate::prompt::spec(m, "random_mode").is_null()
        && (n["widgets_values"][0] == true
            || list(&n["inputs"]).iter().any(|p| {
                !p["link"].is_null()
                    && matches!(text(&p["name"]), "random_mode" | "random_count" | "seed")
            }))
}

/// 必须在处理接线之后执行。旧插件不会消费随机开关，静默丢弃可能使
/// 一整批任务使用空提示词。只有关闭随机模式或显式启用列表抽取，才可映射到固定版。
pub fn adapt(n: &V, m: &V, input: &mut V, links: &V, root: bool) -> Result<()> {
    ensure!(!invalid_mode(n), "{INVALID_MODE}");
    ensure!(!partial_catalog(n, m), "{PARTIAL}");
    if draw::requested(n) {
        draw::apply(n, links, m, root, input)?;
    } else {
        ensure!(!mismatch(n, m), "{MISMATCH}");
    }
    adapt_fields(n, m, input)
}

/// 分支检查只在实际访问到需要抽取的根图库时调用。验证选择器能读懂保存的查询，
/// 并核对控件和接线。此时没有候选页，不能把本次检查产生的参数用于提交。
pub(crate) fn check_page(doc: &V, n: &V, m: &V, input: &mut V) -> Result<usize> {
    let idx = list(&doc["nodes"])
        .iter()
        .position(|item| std::ptr::eq(item, n))
        .context("图库不在根画布")?;
    conversion::plan(doc, idx, m)?;
    settings::Settings::read(n)?;
    let values = &n["widgets_values"];
    ensure!(
        values[1]
            .as_u64()
            .is_some_and(|v| (1..=posts::LIMIT as u64).contains(&v)),
        "单页抽取数量必须在 1 到 {} 之间",
        posts::LIMIT
    );
    ensure!(
        matches!(
            text(&values[3]),
            "fixed" | "increment" | "decrement" | "randomize"
        ),
        "不支持的图库种子策略"
    );
    ensure!(
        n["properties"].is_null() || n["properties"].is_object(),
        "图库属性无效"
    );
    draw::check_inputs(n, input)?;
    adapt_fields(n, m, input)?;
    Ok(idx)
}

fn adapt_fields(n: &V, m: &V, input: &mut V) -> Result<()> {
    if !hidden(m) {
        return Ok(());
    }
    ensure!(names(n).is_some(), "无法识别图库控件顺序，请核对插件版本");
    let data = decode(&input["selection_data"])?;
    let paired = &crate::prompt::spec(m, "random_mode")[1];
    if paired["better_cui_draw"] == 1 && input["random_mode"] == true {
        let count = input["random_count"].as_u64();
        if let Some(count) = count {
            ensure!(
                (1..=posts::LIMIT as u64).contains(&count),
                "单次需抽取 1 至 40 项"
            );
        }
        let len = list(&data["selections"]).len();
        if len == 0 {
            ensure!(
                paired["better_cui_site"] == true,
                "配对图库未启用站点抽取，请先提供候选列表"
            );
            // 在正式排队前显示日期或分级错误。带接线的种子由执行器取得实际值。
            settings::Settings::read(n)?.query.filter.search()?;
        } else if let Some(count) = count {
            ensure!(count <= len as u64, "图库候选不足，请调整抽取数量");
        }
    }
    // 配对版的三项随机参数是必填项。旧固定列表没有这三个位置，补齐时必须
    // 显式关闭随机模式，不能让新节点的默认值改变老工作流的联网行为。
    if list(&n["widgets_values"]).len() <= BASIC.len() && paired["better_cui_draw"] == 1 {
        input["random_mode"] = json!(false);
        input["random_count"] = json!(1);
        input["seed"] = json!(0);
    }
    if crate::prompt::spec(m, "random_mode").is_null() {
        input
            .as_object_mut()
            .unwrap()
            .retain(|k, _| BASIC.contains(&k.as_str()) || !crate::prompt::spec(m, k).is_null());
    }
    Ok(())
}

/// 明确标出空列表的副作用。只在服务端声明配对协议时使用，不能替第三方插件推断。
pub(crate) fn paired_notice(n: &V, meta: &V) -> Option<&'static str> {
    let flags = &crate::prompt::spec(meta, "random_mode")[1];
    if flags["better_cui_draw"] != 1 || n["widgets_values"][0] != true {
        return None;
    }
    let data = decode(&n["widgets_values"][4]).ok()?;
    Some(if !list(&data["selections"]).is_empty() {
        "配对图库 · 按种子抽取已有候选"
    } else if flags["better_cui_site"] != true {
        "配对图库 · 请先添加候选"
    } else if settings::Settings::read(n).is_ok_and(|s| s.query.unrestricted_tags_and_rating()) {
        "运行时查询外部图库 · 不限标签和分级"
    } else {
        "运行时按当前筛选条件查询外部图库"
    })
}

pub fn internal(k: &str) -> bool {
    matches!(
        k,
        "selection_data"
            | "filter_data"
            | "danbooru_gallery_widget"
            | "search_rating"
            | "search_categories"
    )
}

enum Change {
    Add,
    Delete(usize),
    Swap(usize, usize),
}

/// 只更新被编辑条目的 prompt，媒体地址、站点、未知字段和队列附加数据原样保留。
/// 外层属性面板统一同步具名表和撤销记录。未交互时不重新格式化 JSON。
pub fn editor(ui: &mut Ui, raw: &mut V, drawing: bool) {
    let mut root = match decode(raw) {
        Ok(v) => v,
        Err(e) => {
            ui.colored_label(C::LIGHT_RED, e.to_string());
            if let Some(s) = raw.as_str() {
                let mut s = s.to_owned();
                if ui.text_edit_multiline(&mut s).changed() {
                    *raw = json!(s);
                }
            }
            return;
        }
    };
    let entries = root["selections"].as_array_mut().unwrap();
    let len = entries.len();
    ui.horizontal(|ui| {
        ui.strong(format!(
            "{} · {len}",
            if drawing {
                "抽取候选"
            } else {
                "已选条目"
            }
        ));
    });
    ui.weak(if drawing {
        "调整顺序会影响抽取结果。运行时后端可读取选中项的图像地址。"
    } else {
        "按列表顺序输出。含图像地址时，运行会由后端读取图像。"
    });
    let mut change = None;
    let mut edited = false;
    for (i, item) in entries.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("{:02}", i + 1));
                ui.weak(if text(&item["image_url"]).is_empty() {
                    "仅文字"
                } else {
                    "带图像"
                });
                if ui
                    .add_enabled(i > 0, egui::Button::new("↑"))
                    .on_hover_text("上移")
                    .clicked()
                {
                    change = Some(Change::Swap(i, i - 1));
                }
                if ui
                    .add_enabled(i + 1 < len, egui::Button::new("↓"))
                    .on_hover_text("下移")
                    .clicked()
                {
                    change = Some(Change::Swap(i, i + 1));
                }
                if ui.button("移除").clicked() {
                    change = Some(Change::Delete(i));
                }
            });
            let mut prompt = text(&item["prompt"]).to_owned();
            if ui
                .add(
                    egui::TextEdit::multiline(&mut prompt)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .hint_text("输入提示词"),
                )
                .changed()
            {
                item["prompt"] = json!(prompt);
                edited = true;
            }
            ui.add_space(4.);
        });
    }
    if ui.button("＋ 添加文字条目").clicked() {
        change = Some(Change::Add);
    }
    match change {
        Some(Change::Add) => entries.push(json!({"prompt":""})),
        Some(Change::Delete(i)) => {
            entries.remove(i);
        }
        Some(Change::Swap(a, b)) => entries.swap(a, b),
        None if !edited => return,
        None => {}
    }
    *raw = V::String(root.to_string());
}

/// 快照中只缓存画布摘要。限制单行字数，不把长提示词或媒体地址交给每帧排版。
pub struct View {
    pub slot: usize,
    count: usize,
    // 仅保存可见候选的抽取序号，零表示此轮未抽中。
    ranks: Option<Vec<usize>>,
    rows: Vec<(bool, String)>,
    warning: Option<&'static str>,
    restored: bool,
}
impl View {
    pub fn new(n: &V, m: &V) -> Option<Self> {
        let slot = names(n)?.iter().position(|k| k == "selection_data")?;
        // 快照只负责显示候选和种子结果。提交时再在完整图上验证后端和所有边。
        let root = decode(&n["widgets_values"][slot]);
        let mut ranks = None;
        let warning = if root.is_err() {
            Some("选图格式异常 · 请检查属性")
        } else if draw::requested(n) {
            let data = root.as_ref().ok()?;
            let mut positions = vec![0; list(&data["selections"]).len().min(128)];
            let warning = if let Ok(order) = draw::choose(n, data) {
                for (rank, row) in order.into_iter().enumerate() {
                    if let Some(pos) = positions.get_mut(row) {
                        *pos = rank + 1;
                    }
                }
                None
            } else {
                Some("候选或抽取参数无效 · 请检查属性")
            };
            ranks = Some(positions);
            warning
        } else if partial_catalog(n, m) {
            Some("随机控件声明不完整或类型不匹配")
        } else if mismatch(n, m) {
            Some("当前后端不支持随机选图")
        } else if n["widgets_values"][0] == true {
            paired_notice(n, m).or(Some("随机模式 · 请核对后端版本"))
        } else {
            None
        };
        let root = root.unwrap_or_default();
        let entries = list(&root["selections"]);
        let rows = entries
            .iter()
            .take(128)
            .map(|item| {
                let prompt = text(&item["prompt"]);
                let line = if prompt.is_empty() {
                    "空提示词".into()
                } else {
                    prompt
                        .chars()
                        .take(100)
                        .map(|c| if c.is_whitespace() { ' ' } else { c })
                        .collect()
                };
                (!text(&item["image_url"]).is_empty(), line)
            })
            .collect();
        Some(Self {
            slot,
            count: entries.len(),
            ranks,
            rows,
            warning,
            restored: size(n) != pair(&n["size"]),
        })
    }

    pub fn draw(&self, p: &Painter, area: Rect, z: f32, hot: bool) {
        let p = p.with_clip_rect(p.clip_rect().intersect(area));
        let light = C::from_rgb(228, 233, 241);
        let blue = C::from_rgb(134, 189, 255);
        let gray = C::from_rgb(164, 179, 194);
        let line = |y: f32, s: &str, c: C| {
            p.text(
                area.min + vec2(9., y) * z,
                Align2::LEFT_CENTER,
                s,
                crate::canvas::zoom_font(13. * z, p.pixels_per_point()),
                c,
            );
        };
        p.rect_filled(area, 7. * z, C::from_rgb(29, 32, 39));
        line(
            17.,
            &format!(
                "{}   {}",
                if self.ranks.is_some() {
                    "抽取候选"
                } else {
                    "已选条目"
                },
                self.count
            ),
            light,
        );
        p.text(
            area.right_top() + vec2(-10., 17.) * z,
            Align2::RIGHT_CENTER,
            "编辑列表  ›",
            crate::canvas::zoom_font(13. * z, p.pixels_per_point()),
            if hot { C::WHITE } else { blue },
        );
        let mut y = 35.;
        if self.restored {
            line(y + 10., "已按正常高度显示 · 原尺寸保留", gray);
            y += 24.;
        }
        if let Some(w) = self.warning {
            line(y + 10., w, C::from_rgb(250, 193, 108));
            y += 24.;
        }
        if self.count == 0 {
            line(y + 17., "尚无条目，点击此处编辑", gray);
        }
        for (i, (image, prompt)) in self.rows.iter().enumerate() {
            if (y + 62.) * z > area.height() {
                line(
                    y + 10.,
                    &format!("还有 {} 项 · 在属性中查看", self.count - i),
                    gray,
                );
                break;
            }
            let r = Rect::from_min_size(
                area.min + vec2(7., y) * z,
                vec2(area.width() - 14. * z, 56. * z),
            );
            let rank = self.ranks.as_ref().map_or(0, |ranks| ranks[i]);
            p.rect_filled(
                r,
                5. * z,
                if rank > 0 {
                    C::from_rgb(27, 65, 66)
                } else {
                    C::from_rgb(42, 47, 57)
                },
            );
            line(
                y + 15.,
                &format!(
                    "  {:02}    {}{}",
                    i + 1,
                    if rank > 0 {
                        format!("本次第 {rank} 项   ·   ")
                    } else {
                        String::new()
                    },
                    if *image {
                        "图像与提示词"
                    } else {
                        "仅文字"
                    }
                ),
                if rank > 0 {
                    C::from_rgb(115, 226, 197)
                } else {
                    blue
                },
            );
            line(y + 38., &format!("  {prompt}"), light);
            y += 63.;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt;
    #[test]
    fn board_static_and_extended_inputs() -> Result<()> {
        let meta = json!({"input":{"hidden":{"selection_data":["STRING",{}]}},"output_node":true});
        let mut catalog = json!({(CLASS):meta});
        let mut n = prompt::create(CLASS, &meta, [0., 0.]);
        n["id"] = json!(1);
        let compile = |node: &V, m: &V| prompt::compile(&json!({"nodes":[node],"links":[]}), m);
        let inputs = compile(&n, &catalog)?;
        assert_eq!(inputs["1"]["inputs"]["selection_data"], "{}");
        let mut values = json!([
            true,
            2,
            999,
            "fixed",
            r#"{"selections":[{"prompt":"雨"}]}"#,
            "{}",
            "q",
            "r",
            "c",
            "source",
            ""
        ]);
        n["widgets_values"] = values.clone();
        n["widgets_values_named"] = json!({"selection_data":values[4]});
        assert!(
            compile(&n, &catalog)
                .unwrap_err()
                .to_string()
                .contains(MISMATCH)
        );
        let report = |node: &V| crate::compat::Report::scan(&json!({"nodes":[node]}), &catalog);
        assert_eq!(report(&n).incompatible, 1);
        n["mode"] = json!(4);
        assert_eq!(report(&n).incompatible, 0);
        n["mode"] = json!(0);
        n["widgets_values"][0] = json!(false);
        assert_eq!(report(&n).incompatible, 0);
        let fixed = compile(&n, &catalog)?;
        assert_eq!(fixed["1"]["inputs"]["selection_data"], values[4]);
        assert_eq!(fixed["1"]["inputs"].as_object().unwrap().len(), 3);
        n["widgets_values"][4] = json!("{");
        assert!(compile(&n, &catalog).is_err());
        values[0] = json!(true);
        n["widgets_values"] = values;
        catalog[CLASS]["input"]["required"] =
            json!({"random_mode":["BOOLEAN",{}],"seed":["INT",{}],"random_count":["INT",{}]});
        let random = compile(&n, &catalog)?;
        assert_eq!(random["1"]["inputs"]["seed"], 999);
        assert_eq!(random["1"]["inputs"]["random_mode"], true);
        assert_eq!(random["1"]["inputs"]["search_query"], "q");
        assert!(
            random["1"]["inputs"]
                .get("control_after_generate")
                .is_none()
        );
        Ok(())
    }
}
