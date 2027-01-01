//! 用当前连接的节点目录检查整个工作流。只读类型、定义引用和启用状态，
//! 无需构造执行参数，也不执行工作流携带的脚本或安装建议。
use crate::{graph::*, prompt};
use serde_json::Value as V;
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum State {
    Required,
    Incompatible,
    Muted,
    Bypassed,
    Unused,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Required => "阻止提交",
            Self::Incompatible => "版本不兼容",
            Self::Muted => "已禁用",
            Self::Bypassed => "已旁路",
            Self::Unused => "未启用子图",
        }
    }
}

pub struct Issue {
    pub scope: Option<usize>,
    pub idx: usize,
    pub state: State,
}

/// 报告里的下标只在当前文档快照有效。按定义列出位置，按类型统计依赖。
#[derive(Default)]
pub struct Report {
    pub issues: Vec<Issue>,
    pub missing: BTreeSet<String>,
    pub required: BTreeSet<String>,
    // 目录中有同名类但缺少执行所需的控件，不能当作未安装节点计数。
    pub incompatible: usize,
    pub has_output: bool,
}

/// 离线时没有证据说明某个类型缺失。显式的空目录则是一次有效检查。
pub fn unknown(n: &V, catalog: &V, definitions: &[V]) -> bool {
    let class = text(&n["type"]);
    catalog.is_object()
        && !catalog[class].is_object()
        && !prompt::virtual_node(class, catalog)
        && !definitions.iter().any(|d| d["id"] == class)
}

/// 来源来自文件自身，可能已过期。只作本地检索和显示，不能据此下载或运行代码。
pub fn source(n: &V) -> &str {
    ["cnr_id", "aux_id"]
        .into_iter()
        .filter_map(|key| n["properties"][key].as_str())
        .find(|v| !v.trim().is_empty())
        .unwrap_or("来源未知")
}

impl Report {
    pub fn scan(doc: &V, catalog: &V) -> Self {
        let mut report = Self::default();
        if !catalog.is_object() {
            return report;
        }
        let switches = crate::switches::Plan::read(doc).unwrap_or_default();
        let defs = subgraphs(doc);
        let mut lookup = HashMap::new();
        for (i, def) in defs.iter().enumerate() {
            // 与编译器一致，异常的重复 UUID 使用第一个定义。
            if let Some(id) = def["id"].as_str() {
                lookup.entry(id).or_insert(i);
            }
        }

        // 共享定义只需一条启用路径。迭代遍历可终止循环引用，不把多实例组合展开。
        // 编译阶段仍独立检查递归、深度和连线，目录齐全不保证能提交。
        let mut live = HashSet::from([None]);
        let mut pending = vec![None];
        while let Some(scope) = pending.pop() {
            for (idx, n) in list(&graph(doc, scope)["nodes"]).iter().enumerate() {
                if prompt::included(text(&n["type"]), catalog, switches.reported(scope, idx, n))
                    && let Some(&i) = lookup.get(text(&n["type"]))
                    && live.insert(Some(i))
                {
                    pending.push(Some(i));
                }
            }
        }
        for scope in std::iter::once(None).chain((0..defs.len()).map(Some)) {
            let enabled = live.contains(&scope);
            for (idx, n) in list(&graph(doc, scope)["nodes"]).iter().enumerate() {
                let class = text(&n["type"]);
                if lookup.contains_key(class) || prompt::virtual_node(class, catalog) {
                    continue;
                }
                let mode = switches.reported(scope, idx, n);
                if catalog[class].is_object() {
                    let active = enabled && prompt::included(class, catalog, mode);
                    report.has_output |= active && catalog[class]["output_node"] == true;
                    if active
                        && (crate::saved_widgets::conflict(n, &catalog[class]).is_some()
                            || crate::board::partial_catalog(n, &catalog[class])
                            || crate::board::invalid_mode(n)
                            || (if crate::board::draw::requested(n) {
                                crate::board::draw::resolve(
                                    n,
                                    &doc["links"],
                                    &catalog[class],
                                    scope.is_none(),
                                )
                                .is_err()
                            } else {
                                crate::board::mismatch(n, &catalog[class])
                            })
                            || (crate::loop_video::invalid(n)
                                && (scope.is_some()
                                    || crate::loop_video::draft_fps(doc, n, catalog).is_none())))
                    {
                        report.incompatible += 1;
                        report.issues.push(Issue {
                            scope,
                            idx,
                            state: State::Incompatible,
                        });
                    }
                    continue;
                }
                let state = if mode == 2 {
                    State::Muted
                } else if mode == 4 {
                    State::Bypassed
                } else if !enabled {
                    State::Unused
                } else {
                    report.required.insert(class.to_owned());
                    State::Required
                };
                report.missing.insert(class.to_owned());
                report.issues.push(Issue { scope, idx, state });
            }
        }
        report
    }
}

pub(crate) const CATALOG_LIMIT: u64 = 128 * 1024 * 1024;

/// 远程机器可先把 /object_info 保存为 JSON，通过本地快照复现目录和参数问题。
/// 读取失败时绝不回退到默认服务器，避免用另一套插件目录产生误导结果。
pub fn read_catalog(path: &std::path::Path) -> anyhow::Result<V> {
    use anyhow::{Context, ensure};
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .context("无法打开节点目录快照")?
        .take(CATALOG_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= CATALOG_LIMIT,
        "节点目录快照超过 128 MiB"
    );
    // Windows 文本工具可能附加 UTF-8 BOM，HTTP 原始响应通常没有。
    let info: V = serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
        .context("节点目录快照并非有效的 UTF-8 JSON")?;
    validate_catalog(&info)?;
    Ok(info)
}

/// 保存前也检查在线响应，避免把错误响应或空目录保存成看似有效的快照。
pub(crate) fn validate_catalog(info: &V) -> anyhow::Result<()> {
    anyhow::ensure!(
        info.as_object().is_some_and(|o| !o.is_empty()
            && o.values()
                .all(|n| n["input"].is_object() && n["output"].is_array())),
        "请提供 /object_info 的完整 JSON 对象"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn catalog_snapshot_rejects_workflows_and_accepts_utf8_bom() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("object_info.json");
        for bad in [
            "{}",
            r#"{"nodes":[],"links":[]}"#,
            r#"{"error":"failed"}"#,
            "not JSON",
        ] {
            std::fs::write(&file, bad).unwrap();
            assert!(read_catalog(&file).is_err());
        }
        std::fs::write(
            &file,
            "\u{feff}".to_owned() + r#"{"Preview":{"input":{},"output":[]}}"#,
        )
        .unwrap();
        assert!(read_catalog(&file).unwrap()["Preview"]["input"].is_object());
    }

    #[test]
    fn shared_paths_and_inactive_definitions_follow_compiler() {
        let mut doc = json!({"nodes":[{"type":"outer","mode":2},{"type":"outer"},{"type":"A","mode":4},{"type":"Note"},{"type":"GetNode"}],
            "definitions":{"subgraphs":[
            {"id":"outer","nodes":[{"type":"nested"},{"type":"B","mode":2}]},
            {"id":"nested","nodes":[{"type":"A"},{"type":"Out"}]},
            {"id":"unused","nodes":[{"type":"unused"},{"type":"C"}]}
        ]}});
        let meta = json!({"Out":{"output_node":true}});
        assert!(Report::scan(&doc, &V::Null).issues.is_empty());
        let report = Report::scan(&doc, &meta);
        assert!(report.has_output);
        assert_eq!(report.missing.len(), 3);
        assert_eq!(report.required, BTreeSet::from([String::from("A")]));
        assert_eq!(
            report.issues.iter().map(|e| e.state).collect::<Vec<_>>(),
            [
                State::Bypassed,
                State::Muted,
                State::Required,
                State::Unused
            ]
        );
        doc["nodes"][1]["mode"] = json!(4);
        let report = Report::scan(&doc, &meta);
        assert!(!report.has_output && report.required.is_empty());
        doc["nodes"][1]["type"] = json!("unused");
        doc["nodes"][1]["mode"] = json!(0);
        assert!(Report::scan(&doc, &meta).required.contains("C"));
        assert!(prompt::compile(&doc, &meta).is_err());
    }
}
